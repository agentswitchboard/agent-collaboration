use collaboration_protocol::OperationId;
use provider_session_machines::session_lifecycle_machine::SessionLifecycle;

use super::restore_recovery_fixture::RestoreRig;

#[tokio::test(flavor = "current_thread")]
async fn real_create_result_wakes_with_the_adopted_owner_already_live() {
    use provider_session_machines::session_owner::SessionSnapshot;
    use std::{
        future::Future as _,
        sync::{Arc, Mutex},
        task::{Context, Wake, Waker},
    };
    use tokio::sync::{oneshot, watch};

    struct ObserveCreateWake {
        snapshot: watch::Receiver<SessionSnapshot>,
        observed: Mutex<Option<oneshot::Sender<SessionLifecycle>>>,
    }

    impl Wake for ObserveCreateWake {
        fn wake(self: Arc<Self>) {
            if let Some(observed) = self.observed.lock().expect("wake observer").take() {
                let _observer_gone = observed.send(self.snapshot.borrow().lifecycle);
            }
        }
    }

    let rig = RestoreRig::new();
    let host = rig.open_host("restored-in-auto").await;
    let runtime = crate::provider_test_support::fixture_runtime_for(&host, &rig.target.endpoint)
        .expect("provider runtime");
    let (before_adoption, release_create) = runtime.preparation_fixture.pause_create();
    let door = host
        .owner_door(&rig.target.endpoint)
        .expect("real owner door");
    let operation = OperationId::generate();
    let create = door.create_with_harness(
        rig.target.endpoint.clone(),
        operation.clone(),
        provider_session_machines::harness_lifecycle::OpenSetup {
            cwd: rig.root.path().to_owned(),
            scratch_folder: None,
            work_roots: Default::default(),
            workspace_plugin_paths: Vec::new(),
            mcp_session_auth: None,
        },
        Default::default(),
        Default::default(),
    );
    tokio::pin!(create);
    tokio::select! {
        reached = before_adoption => reached.expect("hold create after provider ID"),
        _ = &mut create => panic!("create settled before the provider ID hold"),
    };
    let snapshot = door
        .provisional_snapshots_for_test(&operation)
        .expect("provisional owner watch");
    assert!(matches!(
        snapshot.borrow().lifecycle,
        SessionLifecycle::NotLoaded { .. }
    ));
    let (observed, at_wake) = oneshot::channel();
    {
        let waker = Waker::from(Arc::new(ObserveCreateWake {
            snapshot,
            observed: Mutex::new(Some(observed)),
        }));
        assert!(
            create
                .as_mut()
                .poll(&mut Context::from_waker(&waker))
                .is_pending(),
            "register at the actual create-result receiver while adoption is held"
        );
    }
    release_create
        .send(())
        .expect("allow adoption and create settlement");
    let at_wake = at_wake
        .await
        .expect("the real result sender wakes its caller");
    let Ok(created) = create.await else {
        panic!("create did not complete");
    };
    assert!(!created.session.0.is_empty());
    assert!(
        matches!(at_wake, SessionLifecycle::Live { .. }),
        "Host create result woke its caller before the adopted snapshot was live: {at_wake:?}"
    );
    host.shutdown().await.expect("drain the fixture");
}
