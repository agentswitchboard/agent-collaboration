//! `approvals/DEL-15` M4 through the real path: a parent's explicit mode change is confirmed
//! by the provider and waits for its store write, with the turn idle and the confirmed mode
//! already published. While it waits, the owner refuses an idle-only prompt. The Host's
//! notice watcher treats that run as busy, and the store write's receipt alone, with no other
//! event, wakes it: a batch handed back while the write was held is retried once on the same
//! live run and accepted.
#![expect(
    clippy::unwrap_used,
    reason = "Joined E2E case fails at the unexpected boundary."
)]

use collaboration_contracts::ProviderConversationBackend as _;
use collaboration_protocol::{
    ProviderIdentity, ProviderSettingName, ProviderSettingsSetRequest, SessionId, SessionRef,
};
use provider_session_machines::{
    approval_notice_queue::DrainSettlement, session_turn_machine::SessionTurn,
};

use super::fixture::TwoMacRemoteCreateStack;
use super::parent_approval_support::{ChildHolder, notices_answered, parent_proof};

const PARENT_OPERATION: &str = "019a0000-0000-7000-8000-00000000d1a1";

/// The parent's own creator changing its mode, as a Parent may for a safe mode.
fn mode_change(
    stack: &TwoMacRemoteCreateStack,
    parent: &SessionRef,
    mode: &str,
) -> ProviderSettingsSetRequest {
    ProviderSettingsSetRequest {
        target: parent.clone(),
        actor: ProviderIdentity::Session(SessionRef {
            endpoint: stack.mac_a.endpoint.clone(),
            session_id: SessionId::try_from("owner-bootstrap".to_owned()).unwrap(),
        }),
        setting: ProviderSettingName::Mode,
        value: mode.to_owned(),
    }
}

/// Whether the parent's owner shows an idle turn with a setting change still under way.
fn idle_with_setting_in_progress(stack: &TwoMacRemoteCreateStack, parent: &SessionRef) -> bool {
    let snapshot = stack
        .mac_a
        .supervisor
        .owner_session_snapshot_for_test(parent)
        .unwrap();
    snapshot.turn == SessionTurn::Idle && snapshot.setting_in_progress
}

#[tokio::test]
async fn a_held_mode_write_parks_notices_and_its_receipt_alone_wakes_one_accepted_retry() {
    // Arrange: a live, idle parent whose explicit mode change waits for its store write.
    let stack = TwoMacRemoteCreateStack::start().await;
    let tap = stack.mac_a.prompt_tap();
    let pauses = &stack.mac_a.notice_pauses;
    let supervisor = stack.mac_a.supervisor.clone();
    let (parent, _, _) = stack
        .mac_a
        .start_operator_session(
            PARENT_OPERATION,
            stack.workspace_a.clone(),
            stack.mac_a.root.path(),
        )
        .await;
    let proof = parent_proof(&stack, &parent).await;
    let mut holder = ChildHolder::open(&stack).await;
    let child = holder.delegate_of(&stack, &proof.central_session_id).await;
    let (plan_saving, plan_saved) = supervisor.pause_explicit_mode_record_of(&parent, "plan");
    let plan_change = tokio::spawn({
        let (supervisor, request) = (supervisor.clone(), mode_change(&stack, &parent, "plan"));
        async move { supervisor.settings_set(request).await }
    });
    plan_saving.await.unwrap();
    assert!(idle_with_setting_in_progress(&stack, &parent));

    // Act: a notice arrives while the write is held; the run is busy, so it is kept.
    let kept = holder.raise(&child, 1).await;
    notices_answered(&stack, 1).await;
    assert!(tap.none_waiting().await, "a notice was prompted mid-change");

    // Act: only the write's receipt arrives; the watcher wakes and takes the batch.
    pauses.before_drain_submits.hold_next();
    plan_saved.send(()).unwrap();
    assert_eq!(
        pauses.before_drain_submits.until_held().await,
        vec![kept.clone()]
    );
    plan_change.await.unwrap().unwrap();

    // Act: a second mode change reaches its held write before the batch is submitted, so the
    // owner refuses the batch as busy with its own work.
    let (edits_saving, edits_saved) =
        supervisor.pause_explicit_mode_record_of(&parent, "acceptEdits");
    let edits_change = tokio::spawn({
        let (supervisor, request) = (
            supervisor.clone(),
            mode_change(&stack, &parent, "acceptEdits"),
        );
        async move { supervisor.settings_set(request).await }
    });
    edits_saving.await.unwrap();
    assert!(idle_with_setting_in_progress(&stack, &parent));
    pauses.before_drain_settles.hold_next();
    pauses.before_drain_submits.release();
    assert_eq!(
        pauses.before_drain_settles.until_held().await,
        vec![kept.clone()]
    );
    pauses.before_drain_settles.release();
    assert_eq!(
        pauses.settlements(),
        vec![(vec![kept.clone()], DrainSettlement::BusyRace)]
    );
    assert!(tap.none_waiting().await, "a refused batch reached the peer");

    // Act: only the second write's receipt arrives.
    edits_saved.send(()).unwrap();

    // Assert: the watcher wakes on that alone and retries the same batch once, on the same
    // live run, and it is accepted.
    let retry = tap.next().await;
    assert_eq!(retry.session_id, String::from(parent.session_id.clone()));
    assert!(retry.text.contains(kept.as_str()), "{}", retry.text);
    retry.release().await;
    edits_change.await.unwrap().unwrap();
    assert!(tap.none_waiting().await, "a second retry followed");
    assert_eq!(
        pauses.settlements(),
        vec![
            (vec![kept.clone()], DrainSettlement::BusyRace),
            (vec![kept], DrainSettlement::Accepted),
        ]
    );

    drop(holder);
    stack.close().await;
}
