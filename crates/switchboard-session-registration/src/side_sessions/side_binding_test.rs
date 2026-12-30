use super::{MACHINE, ORG, Rig, WORKSPACE, read_id};

use switchboard_session_read_service::BindingChange;
use switchboard_session_store::side_session_records::{SideOpening, SideReceipt};
use workspace_ids::{AttachmentGeneration, SessionReadAddress};

#[tokio::test]
async fn lease_binding_is_private_until_a_committed_keep_wakes_the_feed() {
    let rig = Rig::open().await;
    let target = rig.record("in-workspace").await;
    let machine = MACHINE.parse().unwrap();
    let child = SessionReadAddress {
        machine_id: machine,
        session_id: read_id("in-workspace"),
        attachment_generation: AttachmentGeneration::INITIAL,
    };
    let open = SideOpening {
        id: "019abcde-f001-7a23-8b45-6789abcdef31".parse().unwrap(),
        request: "019abcde-f001-7a23-8b45-6789abcdef32".parse().unwrap(),
        lease: "019abcde-f001-7a23-8b45-6789abcdef33".parse().unwrap(),
        owner: "019abcde-f001-7a23-8b45-6789abcdef34".parse().unwrap(),
        workspace: Some(WORKSPACE.parse().unwrap()),
        parent: SessionReadAddress {
            session_id: read_id("parent"),
            ..child.clone()
        },
        child: child.clone(),
        endpoint: target.endpoint.clone(),
    };
    rig.sessions
        .lock()
        .await
        .reserve_side_binding(&open, 30)
        .await
        .unwrap();
    rig.sessions
        .lock()
        .await
        .confirm_side_binding(&open, 30)
        .await
        .unwrap();
    rig.bind_to_workspace("in-workspace", 1).await;
    let delta = || {
        rig.directory
            .registered_workspace_for_session(&child.machine_id, ORG, &child.session_id)
    };
    assert!(rig.workspaces().await.is_empty());
    assert!(matches!(delta().await, Some(None)));
    use std::{sync::Arc, time::Duration};
    use switchboard_session_read_service::ReadSessionDirectory;
    use switchboard_session_store::side_session_records::LeaseLifetime;
    let clock = Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::from_timestamp_millis(1000).unwrap(),
    ));
    let entry = rig.directory.locate(&child.session_id).await.unwrap();
    assert!(
        rig.directory
            .side_access(&entry, &open.owner, None, clock.clone(), false)
            .await
            .is_none()
    );
    assert!(
        rig.directory
            .side_access(
                &entry,
                &MACHINE.parse().unwrap(),
                Some(&open.lease),
                clock.clone(),
                true
            )
            .await
            .is_none()
    );
    let follow = || {
        rig.directory
            .side_access(&entry, &open.owner, Some(&open.lease), clock.clone(), true)
    };
    let first = follow().await.unwrap();
    let second = follow().await.unwrap();
    drop(first);
    clock.advance(Duration::from_secs(601)).unwrap();
    {
        let mut held = rig.sessions.lock().await;
        assert!(held.sweep_side_sessions(602000).await.unwrap().is_empty());
        assert_eq!(
            held.side_session(&target).await.unwrap().unwrap().lifetime,
            LeaseLifetime::Followed
        );
    }
    drop(second);
    clock.advance(Duration::from_secs(599)).unwrap();
    let joined = follow().await.unwrap();
    assert!(joined.0);
    drop(joined);
    let mut changes = rig.directory.subscribe_commits().await;
    let mut store = rig.sessions.lock().await;
    store.flush_side_disconnects().await.unwrap();
    let side = store.side_session(&target).await.unwrap().unwrap();
    assert_eq!(
        side.lifetime,
        LeaseLifetime::Unfollowed {
            since_ms: 1_201_000,
            expires_ms: 1_801_000
        }
    );
    let request = "019abcde-f001-7a23-8b45-6789abcdef35".parse().unwrap();
    let kept = SideReceipt::Kept {
        session: child.clone(),
    };
    store
        .begin_side_keep(&side, &child, &request, 1_201_001)
        .await
        .unwrap();
    let side = store.side_session(&target).await.unwrap().unwrap();
    assert_eq!(
        store
            .settle_side_keep(&side, true, false, 1_201_002)
            .await
            .unwrap(),
        kept
    );
    drop(store);
    changes.changed().await.unwrap();
    let BindingChange::Sessions(ids) = rig.directory.take_binding_change(&mut changes).await else {
        panic!("expected child delta")
    };
    assert_eq!(ids.as_slice(), std::slice::from_ref(&child.session_id));
    assert_eq!(delta().await.unwrap().unwrap().session_id, "in-workspace");
    assert_eq!(rig.workspaces().await.len(), 1);
}
