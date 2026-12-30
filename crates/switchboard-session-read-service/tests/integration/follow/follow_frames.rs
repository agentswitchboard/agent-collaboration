use super::*;
/// Every frame up to and including the end frame.
pub async fn drain<Frames: FollowFrames>(frames: &mut Frames) -> Vec<FollowFrame> {
    let mut seen = Vec::new();
    while let Some(frame) = frames.next_frame().await {
        let end = matches!(frame, FollowFrame::End { .. });
        seen.push(frame);
        if end {
            break;
        }
    }
    seen
}

/// The next frame, stepping the injected clock while it waits so coalesced text is sent. No
/// wall clock is read; a frame that never comes fails after a bounded number of steps.
pub async fn next_stepping_clock<Frames: FollowFrames>(
    frames: &mut Frames,
    clock: &ManualClock,
    step: std::time::Duration,
) -> FollowFrame {
    let mut next = std::pin::pin!(frames.next_frame());
    for _ in 0..100_000 {
        tokio::select! {
            biased;
            frame = &mut next => return frame.expect("a frame before the stream ended"),
            () = tokio::task::yield_now() => clock.advance(step).expect("advance"),
        }
    }
    panic!("no frame arrived");
}

/// The next frame if it arrives within `turns` scheduler turns, without moving any clock;
/// `None` when the stream has nothing to say promptly.
pub async fn next_within_turns<Frames: FollowFrames>(
    frames: &mut Frames,
    turns: usize,
) -> Option<FollowFrame> {
    let mut next = std::pin::pin!(frames.next_frame());
    for _ in 0..turns {
        tokio::select! {
            biased;
            frame = &mut next => return frame,
            () = tokio::task::yield_now() => {}
        }
    }
    None
}
