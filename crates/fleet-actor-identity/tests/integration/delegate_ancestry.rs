use super::*;
#[test]
fn hegel_delegate_depth_uses_immutable_ancestry_and_rejects_corrupt_edges() {
    use hegel::generators as gs;
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut reached = [false; 2];
    hegel::Hegel::new(|case: hegel::TestCase| {
        let ended = case.draw(gs::integers::<u8>().max_value(1));
        let suffix = case.draw(gs::integers::<u16>().min_value(100).max_value(999));
        runtime.block_on(check_delegate_ancestry(ended == 1, suffix));
        reached[usize::from(ended)] = true;
    })
    .settings(hegel::Settings::new().test_cases(24))
    .run();
    assert_eq!(reached, [true; 2]);
}

async fn check_delegate_ancestry(ended: bool, suffix: u16) {
    use fleet_identity_protocol::{
        CheckSessionStartEligibility, HarnessKind, RemoteSessionAccess, SessionStartEligibility,
        SessionStartExecution, StartAuthority,
    };
    let mut store = SessionStoreFixture::new().await;
    let connection = store.capture_connection(1_000).await;
    let (root, root_secret) = registered(
        store
            .apply(Operation::Register(register(&format!("root-{suffix}"))), 0)
            .await
            .unwrap(),
    );
    let (child, child_secret) = registered(
        store
            .apply(
                Operation::Register(delegate("child", &root, &root_secret, None)),
                1,
            )
            .await
            .unwrap(),
    );
    let proposal = |id: &CentralSessionId, presented| CheckSessionStartEligibility {
        execution: SessionStartExecution::new(
            "op-1".into(),
            "auto".into(),
            RemoteSessionAccess::WorkspaceWrite,
        )
        .unwrap(),
        workspace_id: workspace(WORKSPACE),
        agent_program: HarnessKind::Claude,
        authority: StartAuthority::Session {
            session_id: id.clone(),
            presented,
        },
    };
    let root_start = proposal(&root, presented(&root_secret));
    assert!(matches!(
        store
            .start_eligibility(&connection, &root_start)
            .await
            .unwrap(),
        SessionStartEligibility::Eligible { .. }
    ));
    if ended {
        store
            .apply(crate::lifecycle::end_by_id(&root), 2)
            .await
            .unwrap();
    }
    let child_start = proposal(&child, presented(&child_secret));
    assert!(matches!(
        store
            .start_eligibility(&connection, &child_start)
            .await
            .unwrap(),
        SessionStartEligibility::Eligible { .. }
    ));
    let (grandchild, proof) = registered(
        store
            .apply(
                Operation::Register(delegate("grandchild", &child, &child_secret, None)),
                3,
            )
            .await
            .unwrap(),
    );
    let nested_start = proposal(&grandchild, presented(&proof));
    assert_eq!(
        store
            .start_eligibility(&connection, &nested_start)
            .await
            .unwrap(),
        SessionStartEligibility::Refused {
            reason: RegisterSessionRefusal::CreatorNotAllowed {}
        }
    );
    let mut db = store.open().await;
    for corrupt_parent in [&grandchild, &child] {
        sqlx::query(
            "UPDATE actor_machine_sessions SET creator_actor_id=? WHERE central_session_id=?",
        )
        .bind(corrupt_parent.as_str())
        .bind(child.as_str())
        .execute(&mut db)
        .await
        .unwrap();
        sqlx::query("UPDATE actor_delegates SET parent_session_id=? WHERE delegate_session_id=?")
            .bind(corrupt_parent.as_str())
            .bind(child.as_str())
            .execute(&mut db)
            .await
            .unwrap();
        assert!(matches!(
            store.checked_facts(&grandchild).await,
            Err(central_storage::StoreFailure::Corrupt { .. })
        ));
        assert!(matches!(
            store.start_eligibility(&connection, &nested_start).await,
            Err(central_storage::StoreFailure::Corrupt { .. })
        ));
    }
    sqlx::query("DELETE FROM actor_delegates WHERE delegate_session_id=?")
        .bind(child.as_str())
        .execute(&mut db)
        .await
        .unwrap();
    assert!(matches!(
        store.start_eligibility(&connection, &child_start).await,
        Err(central_storage::StoreFailure::Corrupt { .. })
    ));
}
