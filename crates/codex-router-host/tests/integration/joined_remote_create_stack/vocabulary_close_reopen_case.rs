//! Real Host E2E proof for T-0225 Change 2: a Mac whose WebSocket upgrade omits
//! `x-switchboard-mac-vocabulary` (matching `v0.1.257`, via `ws_wire_tap`'s
//! header-drop switch) closes and reopens one of its sessions. Central and the
//! Mac must both agree the session is closed (and stopped on the Mac), and
//! reopen must restore both sides to open.

use central_storage::SqlValue;
use collaboration_contracts::ProviderConversationBackend;
use collaboration_protocol::{
    ConversationCloseRequest, ConversationOperationSettlement, ConversationOperationWaitOutput,
    ConversationOperationWaitRequest, ConversationReopenRequest, OperationId, PositiveSeconds,
    ProviderIdentity, ProviderSessionInspectRequest, ProviderSessionState,
};
use switchboard_session_store_contracts::SessionDesiredState;

use super::{fixture::TwoMacRemoteCreateStack, fixture_central_rows::central_rows};

#[tokio::test]
async fn mac_without_vocabulary_header_closes_stops_and_reopens_session() {
    let stack = TwoMacRemoteCreateStack::start_without_mac_vocabulary_header().await;
    let mac = &stack.mac_a;
    let (target, central_session_id, _token) = mac
        .start_operator_session(
            "019a0000-0000-7000-8000-00000000c201",
            stack.workspace_a.clone(),
            mac.root.path(),
        )
        .await;
    let wire = mac.wire.log();
    assert!(
        wire.vocabulary_headers_seen() >= 1,
        "relay must have seen x-switchboard-mac-vocabulary from the Mac"
    );
    assert_eq!(
        wire.vocabulary_headers_forwarded(),
        0,
        "relay must not have forwarded x-switchboard-mac-vocabulary to Central"
    );
    assert_eq!(
        wire.vocabulary_headers_dropped(),
        wire.vocabulary_headers_seen(),
        "relay must have dropped every x-switchboard-mac-vocabulary header from the Mac"
    );
    let before_close = mac
        .supervisor
        .inspect_session(ProviderSessionInspectRequest {
            target: target.clone(),
        })
        .await
        .expect("inspect session before close");
    assert_eq!(
        before_close.state,
        ProviderSessionState::Idle,
        "session should be loaded and idle before close"
    );

    let caller = ProviderIdentity::Human {
        human_id: message_board::HumanId::try_from("mac-a-operator".to_owned()).unwrap(),
    };
    let close_op =
        OperationId::try_from("019a0000-0000-7000-8000-00000000c202".to_owned()).unwrap();
    mac.supervisor
        .close(ConversationCloseRequest {
            operation_id: close_op.clone(),
            target: target.clone(),
            generation: None,
            requested_by: caller.clone(),
            approver: caller.clone(),
        })
        .await
        .unwrap_or_else(|error| panic!("close without vocabulary header failed: {error:?}"));
    let close_wait = mac
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: close_op,
            timeout_seconds: PositiveSeconds::try_from(15).unwrap(),
        })
        .await
        .unwrap_or_else(|error| panic!("close wait failed: {error:?}"));
    assert!(
        matches!(
            &close_wait.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Closed { target: got, .. }
            } if got == &target
        ),
        "expected Closed settlement on Mac, got {:?}",
        close_wait.output
    );

    // Mac persisted Closed and stopped the session.
    let local_state = mac
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .expect("Mac kept closed session record")
        .desired_state;
    assert!(
        matches!(local_state, SessionDesiredState::Closed { .. }),
        "expected Mac desired_state Closed, got {local_state:?}"
    );
    let after_close = mac
        .supervisor
        .inspect_session(ProviderSessionInspectRequest {
            target: target.clone(),
        })
        .await
        .expect("inspect session after close");
    assert_eq!(
        after_close.state,
        ProviderSessionState::Closed,
        "Mac must report the session closed"
    );

    // Central persisted session_state = 'closed' with non-null closed_at.
    let rows = central_rows(
        &stack,
        "SELECT session_state, closed_at FROM actor_machine_sessions WHERE central_session_id = ?",
        central_session_id.as_str(),
    )
    .await;
    let [row] = rows.as_slice() else {
        panic!("expected 1 Central session row, got {rows:?}");
    };
    assert!(
        matches!(
            row.as_slice(),
            [SqlValue::Text(state), SqlValue::Text(_)] if state == "closed"
        ),
        "expected Central session closed with closed_at, got {row:?}"
    );

    // Reopen on the same headerless Mac connection.
    let reopen_op =
        OperationId::try_from("019a0000-0000-7000-8000-00000000c203".to_owned()).unwrap();
    mac.supervisor
        .reopen(ConversationReopenRequest {
            operation_id: reopen_op.clone(),
            target: target.clone(),
            generation: None,
            requested_by: caller.clone(),
            approver: caller,
        })
        .await
        .unwrap_or_else(|error| panic!("reopen without vocabulary header failed: {error:?}"));
    let reopen_wait = mac
        .supervisor
        .wait(ConversationOperationWaitRequest {
            operation_id: reopen_op,
            timeout_seconds: PositiveSeconds::try_from(15).unwrap(),
        })
        .await
        .unwrap_or_else(|error| panic!("reopen wait failed: {error:?}"));
    assert!(
        matches!(
            &reopen_wait.output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Reopened { target: got }
            } if got == &target
        ),
        "expected Reopened settlement on Mac, got {:?}",
        reopen_wait.output
    );

    let local_after_reopen = mac
        .store
        .lock()
        .await
        .session_record(&target)
        .await
        .unwrap()
        .expect("Mac kept reopened session record")
        .desired_state;
    assert_eq!(local_after_reopen, SessionDesiredState::Open);
    let after_reopen = mac
        .supervisor
        .inspect_session(ProviderSessionInspectRequest {
            target: target.clone(),
        })
        .await
        .expect("inspect session after reopen");
    assert_eq!(
        after_reopen.state,
        ProviderSessionState::Unloaded,
        "reopened session must be Unloaded, proving close stopped the live owner"
    );

    let rows_after_reopen = central_rows(
        &stack,
        "SELECT session_state, closed_at FROM actor_machine_sessions WHERE central_session_id = ?",
        central_session_id.as_str(),
    )
    .await;
    let [row_after_reopen] = rows_after_reopen.as_slice() else {
        panic!("expected 1 Central session row after reopen, got {rows_after_reopen:?}");
    };
    assert!(
        matches!(
            row_after_reopen.as_slice(),
            [SqlValue::Text(state), SqlValue::Null] if state == "active"
        ),
        "expected Central session active with NULL closed_at after reopen, got {row_after_reopen:?}"
    );

    stack.close().await;
}
