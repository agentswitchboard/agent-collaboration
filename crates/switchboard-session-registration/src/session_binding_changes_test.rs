use super::*;
use std::{future::Future, task::Poll};

#[tokio::test]
async fn interactive_binding_changes_leave_the_managed_workspace_visible() {
    let rig = Rig::open().await;
    rig.record("in-workspace").await;
    rig.bind_to_workspace("in-workspace", 3).await;
    let id = read_id("interactive");
    let write = credential_write(
        "019abcde-f001-7a23-8b45-6789abcdef26",
        id.as_str(),
        ENDPOINT,
        StoredCredentialHarness::Claude,
    );
    rig.credentials
        .lock()
        .await
        .save_session_credential(&write, 10)
        .await
        .unwrap();
    let rows = rig.workspaces().await;
    assert_eq!(rows.len(), 2);
    assert!(
        rows.iter()
            .any(|row| row.session_id == "in-workspace" && row.attachment_generation == 3)
    );
    let interactive = rows
        .iter()
        .find(|row| row.session_id == id.as_str())
        .unwrap();
    assert_eq!(interactive.service_id, SERVICE);
    assert_eq!(interactive.endpoint_id, ENDPOINT);
    assert_eq!(interactive.workspace_id.as_str(), WORKSPACE);
    assert_eq!(interactive.attachment_generation, 1);
    for (machine, org) in [(SERVICE, ORG), (MACHINE, SERVICE)] {
        assert!(
            rig.directory
                .registered_workspaces(&machine.parse().unwrap(), org)
                .await
                .unwrap()
                .is_empty()
        );
    }

    let first = rig.directory.locate(&id).await.unwrap();
    let next = write.with_attachment_generation(2).unwrap();
    rig.credentials
        .lock()
        .await
        .upsert_authorized_session_credential(&next, 20)
        .await
        .unwrap();
    assert!(rig.directory.hold_entry(&id, &first).await.is_none());
    let second = rig.directory.locate(&id).await.unwrap();
    assert_eq!(second.attachment_generation.get(), 2);
    assert!(rig.directory.hold_entry(&id, &second).await.is_some());
    assert!(
        rig.workspaces()
            .await
            .iter()
            .any(|row| row.session_id == id.as_str() && row.attachment_generation == 2)
    );
    assert!(
        rig.credentials
            .lock()
            .await
            .delete_session_credential_by_agent_session_id(&id)
            .await
            .unwrap()
    );
    assert!(rig.directory.locate(&id).await.is_none());
    assert!(rig.directory.hold_entry(&id, &second).await.is_none());
    assert!(rig.directory.address_of(&first.log_key).await.is_none());
    let remaining = rig.workspaces().await;
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].session_id, "in-workspace");
}

#[tokio::test]
async fn committed_endpoint_disagreement_and_withdrawal_hide_the_same_binding_from_both_readers() {
    let rig = Rig::open().await;
    let id = read_id("in-workspace");
    let machine = "019abcde-f001-7a23-8b45-6789abcdef21".parse().unwrap();
    let org = "019abcde-f001-7a23-8b45-6789abcdef22";
    let BindingChanges {
        sessions: mut registrations,
        mut credentials,
        read_scope,
        ..
    } = rig.directory.subscribe_commits().await;
    rig.record(id.as_str()).await;
    assert!(registrations.has_changed().unwrap());
    registrations.borrow_and_update();
    assert_eq!(
        rig.sessions
            .lock()
            .await
            .list_registered_attachments()
            .await
            .unwrap()
            .len(),
        1
    );
    for (endpoint, visible) in [("codex-local", false), (ENDPOINT, true)] {
        rig.save_credential(id.as_str(), 2, endpoint, StoredCredentialHarness::Claude)
            .await;
        assert!(credentials.has_changed().unwrap());
        credentials.borrow_and_update();
        assert_eq!(rig.directory.locate(&id).await.is_some(), visible);
        assert_eq!(
            rig.directory
                .registered_workspaces(&machine, org)
                .await
                .unwrap()
                .len(),
            usize::from(visible)
        );
        assert!(
            rig.credentials
                .lock()
                .await
                .delete_session_credential_by_agent_session_id(&id)
                .await
                .unwrap()
        );
        assert!(credentials.has_changed().unwrap());
        credentials.borrow_and_update();
        assert!(rig.directory.locate(&id).await.is_none());
        assert!(
            rig.directory
                .registered_workspaces(&machine, org)
                .await
                .unwrap()
                .is_empty()
        );
    }
    assert!(!registrations.has_changed().unwrap());
    assert!(!read_scope.has_changed().unwrap());
}

#[tokio::test]
async fn installing_read_scope_withdraws_a_binding_without_store_commits() {
    let rig = Rig::open().await;
    let id = read_id("in-workspace");
    rig.record(id.as_str()).await;
    rig.bind_to_workspace(id.as_str(), 1).await;
    let mut changes = rig.directory.binding_changes().await.unwrap();
    assert!(rig.directory.locate(&id).await.is_some());
    let previous = *changes.read_scope.borrow();

    rig.sessions
        .lock()
        .await
        .restrict_registered_reads(|_, _| false);

    assert!(!changes.sessions.has_changed().unwrap());
    assert!(!changes.credentials.has_changed().unwrap());
    assert!(
        changes.read_scope.has_changed().unwrap(),
        "install did not publish read scope"
    );
    {
        let wake = changes.changed();
        tokio::pin!(wake);
        let observed = std::future::poll_fn(|cx| Poll::Ready(wake.as_mut().poll(cx))).await;
        assert!(matches!(observed, Poll::Ready(Ok(()))));
    }
    assert_eq!(*changes.read_scope.borrow(), previous + 1);
    assert!(!changes.read_scope.has_changed().unwrap());
    assert!(rig.directory.locate(&id).await.is_none());
}
