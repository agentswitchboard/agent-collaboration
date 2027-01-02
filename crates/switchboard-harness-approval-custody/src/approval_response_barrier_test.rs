use super::{PermissionResponseBarrier, ResponseCommitDisposition};
use crate::observe_cancellation;
use std::sync::Arc;
use switchboard_harness_contracts::PendingTurnResponse;
use tokio_util::sync::CancellationToken;

#[tokio::test]
async fn open_barrier_tracks_pending_responses_and_drains_when_last_guard_drops() {
    let barrier = Arc::new(PermissionResponseBarrier::default());
    let peer = observe_cancellation(CancellationToken::new());
    let cancelling = CancellationToken::new();

    let first_a = barrier
        .track(
            "request_permission",
            "req-1".into(),
            Arc::clone(&peer),
            cancelling.clone(),
        )
        .expect("open barrier admits first guard");
    let first_b = barrier
        .track(
            "request_permission",
            "req-1".into(),
            Arc::clone(&peer),
            cancelling.clone(),
        )
        .expect("open barrier admits duplicate-key guard");
    let second = barrier
        .track("ask_question", "req-2".into(), peer, cancelling)
        .expect("open barrier admits second key");

    assert!(barrier.is_open());
    assert!(first_a.scope_is_active());
    assert_eq!(
        first_a.commit(|disposition| disposition),
        ResponseCommitDisposition::Open
    );
    assert_eq!(
        barrier.pending_responses(),
        vec![
            PendingTurnResponse {
                method: "ask_question",
                request_id: "req-2".into(),
            },
            PendingTurnResponse {
                method: "request_permission",
                request_id: "req-1".into(),
            },
        ]
    );

    let drained = barrier.wait_drained();
    tokio::pin!(drained);
    let mut still_pending = false;
    tokio::select! {
        biased;
        () = &mut drained => {}
        () = std::future::ready(()) => {
            still_pending = true;
        }
    }
    assert!(
        still_pending,
        "wait_drained must not resolve while guards remain"
    );

    drop(first_a);
    assert_eq!(barrier.pending_responses().len(), 2);
    drop(first_b);
    assert_eq!(
        barrier.pending_responses(),
        vec![PendingTurnResponse {
            method: "ask_question",
            request_id: "req-2".into(),
        }]
    );

    drop(second);
    assert!(barrier.pending_responses().is_empty());
    drained.await;
}

#[test]
fn closing_barrier_fences_late_admissions_and_prioritizes_peer_withdrawal() {
    let barrier = Arc::new(PermissionResponseBarrier::default());
    let peer_token = CancellationToken::new();
    let peer = observe_cancellation(peer_token.clone());
    let cancelling = CancellationToken::new();

    let guard = barrier
        .track(
            "request_permission",
            "req-9".into(),
            Arc::clone(&peer),
            cancelling.clone(),
        )
        .expect("open barrier tracks request");

    assert!(barrier.close(), "close reports active pending responses");
    assert!(!barrier.is_open());
    assert!(
        barrier
            .track("request_permission", "req-late".into(), peer, cancelling)
            .is_none(),
        "closed barrier refuses late admissions"
    );
    assert!(!guard.scope_is_active());
    assert_eq!(
        guard.commit(|disposition| disposition),
        ResponseCommitDisposition::ScopeClosed
    );

    peer_token.cancel();
    assert_eq!(
        guard.commit(|disposition| disposition),
        ResponseCommitDisposition::PeerWithdrawn
    );

    drop(guard);
    assert!(!barrier.close(), "close reports false once drained");
}

#[tokio::test]
async fn cancelling_token_fences_active_scope_and_observe_cancellation_notifies() {
    let barrier = Arc::new(PermissionResponseBarrier::default());
    let peer_token = CancellationToken::new();
    let observed_peer = observe_cancellation(peer_token.clone());
    let cancelling = CancellationToken::new();

    assert!(!observed_peer.is_cancelled());
    let guard = barrier
        .track(
            "request_permission",
            "req-cancel".into(),
            Arc::clone(&observed_peer),
            cancelling.clone(),
        )
        .expect("open barrier tracks request");
    assert!(guard.scope_is_active());

    cancelling.cancel();
    assert!(barrier.is_open());
    assert!(!guard.scope_is_active());

    peer_token.cancel();
    assert!(observed_peer.is_cancelled());
    observed_peer.cancelled().await;
}
