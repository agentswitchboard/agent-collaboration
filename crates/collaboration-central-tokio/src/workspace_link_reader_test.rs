use super::*;
use futures_util::{FutureExt, stream};
use router_clock::ManualClock;
use std::cell::Cell;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn a_full_queue_leaves_frame_seventeen_unread_and_preserves_arrival_order() {
    let clock = ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap());
    let (_outgoing, calls) = crate::machine_call_queue::channel(CancellationToken::new());
    let (tx, mut rx) = mpsc::channel(MAX_DEFERRED_FRAMES);
    let reads = Cell::new(0);
    let frames = stream::iter((1..=17).map(|ordinal| {
        reads.set(ordinal);
        Ok(Message::Text(ordinal.to_string().into()))
    }));
    let reader = read_machine_frames(frames, tx, calls.reply_inbox(), &clock);
    tokio::pin!(reader);

    assert!(reader.as_mut().now_or_never().is_none());
    assert_eq!(reads.get(), 16);
    for ordinal in 1..=17 {
        let Message::Text(text) = rx.try_recv().unwrap().unwrap() else {
            panic!("missing buffered text");
        };
        assert_eq!(text.as_str(), ordinal.to_string());
        if ordinal == 1 {
            assert!(reader.as_mut().now_or_never().is_none());
            assert_eq!(reads.get(), 17);
        }
    }
    assert!(reader.as_mut().now_or_never().is_some());
}

#[tokio::test]
async fn a_close_ends_the_reader_even_with_ordinary_frames_waiting() {
    let clock = ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap());
    let (_outgoing, calls) = crate::machine_call_queue::channel(CancellationToken::new());
    let (tx, rx) = mpsc::channel(MAX_DEFERRED_FRAMES);
    let frames = stream::iter([Ok(Message::Text("queued".into())), Ok(Message::Close(None))])
        .chain(stream::pending());
    assert!(
        read_machine_frames(frames, tx, calls.reply_inbox(), &clock)
            .now_or_never()
            .is_some()
    );
    assert_eq!(rx.len(), 1);
}

#[tokio::test]
async fn close_does_not_cancel_a_request_waiting_for_its_turn() {
    let clock = ManualClock::new("2030-01-01T12:00:00Z".parse().unwrap());
    let (_outgoing, calls) = crate::machine_call_queue::channel(CancellationToken::new());
    let (tx, mut rx) = mpsc::channel::<Incoming>(MAX_DEFERRED_FRAMES);
    let closed = CancellationToken::new();
    let (release, held) = tokio::sync::oneshot::channel::<()>();
    let finished = Cell::new(false);
    let dispatch = async {
        let frame = rx.recv().await.unwrap().unwrap();
        assert!(matches!(frame, Message::Text(_)));
        held.await.unwrap();
        finished.set(true);
        assert!(rx.recv().await.is_none());
    };
    let frames = stream::iter([
        Ok(Message::Text("request".into())),
        Ok(Message::Close(None)),
    ]);
    let read = read_machine_frames(frames, tx, calls.reply_inbox(), &clock);
    let mut serving = Box::pin(drain_on_close(read, dispatch, closed.clone()));
    assert!(serving.as_mut().now_or_never().is_none());
    assert!(closed.is_cancelled());
    assert!(!finished.get());
    release.send(()).unwrap();
    serving.await;
    assert!(finished.get());
}
