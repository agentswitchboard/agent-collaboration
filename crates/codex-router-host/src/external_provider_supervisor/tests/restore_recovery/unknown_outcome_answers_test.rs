//! What an earlier unknown end does to the next message, through the store and the
//! supervisor's own admission.
use super::*;

/// As a Router that stopped in the middle left it.
async fn store_unknown(
    rig: &RestoreRig,
    kind: ProviderOperationKind,
    on_session: bool,
) -> OperationId {
    let operation = OperationId::generate();
    let mut store = rig.store().await;
    store
        .admit(ProviderOperationAdmission {
            operation_id: operation.clone(),
            operation_kind: kind,
            binding: ConversationBindingIdentity::ExternalProvider { binding: binding() },
            admitted_at_ms: 1,
        })
        .await
        .unwrap();
    if on_session {
        store
            .record_target(&operation, &rig.target, 2)
            .await
            .unwrap();
    }
    store.mark_may_have_dispatched(&operation, 3).await.unwrap();
    store.close().await.unwrap();
    operation
}

#[tokio::test]
async fn a_message_behind_an_unknown_close_reads_what_can_help() {
    let rig = RestoreRig::new();
    rig.seed_session().await;
    let close = store_unknown(&rig, ProviderOperationKind::ConversationClose, true).await;
    let host = rig.open_host("restored-in-auto").await;
    let refused = host
        .prompt(rig.prompt_request(OperationId::generate(), "after the close"))
        .await
        .expect_err("nobody knows whether the session is closed");
    assert_eq!(refused.kind, ConversationOperationFailureKind::Busy);
    assert_eq!(
        String::from(refused.message),
        format!(
            "nobody knows whether an earlier close or reopen of this session took effect; close or reopen it again, and if it still waits, it takes work again after its program has restarted ({})",
            close.as_str()
        )
    );
    host.shutdown().await.expect("shutdown");
}

#[tokio::test]
async fn an_older_unknown_create_does_not_hold_back_a_message_to_a_session() {
    let rig = RestoreRig::new();
    rig.seed_session().await;
    let create = store_unknown(&rig, ProviderOperationKind::ConversationCreate, false).await;
    let host = rig.open_host("restored-in-auto").await;
    rig.assert_loads(&host).await;
    let prompt = OperationId::generate();
    host.prompt(rig.prompt_request(prompt.clone(), "to the saved session"))
        .await
        .expect("the create is about no session");
    host.wait(wait_request(prompt))
        .await
        .expect("the prompt runs");
    let row = rig.store().await.inspect(&create).await.unwrap().unwrap();
    assert_eq!(row.stage, ProviderOperationStage::MayHaveDispatched);
    host.shutdown().await.expect("shutdown");
}
