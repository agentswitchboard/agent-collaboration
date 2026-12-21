use std::collections::BTreeSet;

use fleet_actor_identity::{
    ListSessionsRequest, RecordedSessionCreator, RegisteredSessionState, SessionListError,
    SessionListMode, SessionListPageSize, SessionListScope,
};
use fleet_identity_protocol::{EnrollmentId, OrganizationId, SessionKind};
use workspace_ids::{CentralSessionId, MachineId};

use super::{
    enrollment_endings::replace_enrollment,
    fixtures::{
        Operation, SessionStoreFixture, WORKSPACE, delegate, id, register, registered, time,
    },
};

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

fn organization_page(mode: SessionListMode, size: u16) -> ListSessionsRequest {
    ListSessionsRequest {
        scope: SessionListScope::Organization {},
        mode,
        page_size: SessionListPageSize::try_from(size).unwrap(),
        cursor: None,
    }
}

#[tokio::test]
async fn list_sessions_enforces_window_cursor_ties_concurrent_registers_delegates_and_revocation() {
    let mut store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let other_org: OrganizationId = id(701).try_into().unwrap();
    let machine_a = store.caller.machine_id.clone();
    let machine_b: MachineId = id(20).parse().unwrap();
    let enrollment_b: EnrollmentId = id(21).try_into().unwrap();
    store.add_machine(&machine_b, &enrollment_b, 22).await;
    store.allow(&machine_b, WORKSPACE).await;

    // A session registered 31 days ago, seeded as stored rows.
    let old_id: CentralSessionId = id(50).parse().unwrap();
    let registered_long_ago = "2026-10-22T09:59:59.000Z";
    store
        .execute(
            "INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)",
            &[old_id.as_str(), registered_long_ago, registered_long_ago],
        )
        .await;
    store
        .execute(
            "INSERT INTO actor_machine_sessions (central_session_id,launch_machine_id,launch_enrollment_id,launch_agent_session_id,current_machine_id,current_enrollment_id,current_agent_session_id,attachment_generation,workspace_id,agent_program,session_kind,creator_kind,secret_hash,secret_binding_state,session_state,registered_at,created_at,updated_at) VALUES (?1,?2,?3,'old-31d',?2,?3,'old-31d',1,?4,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','unconfirmed','active',?5,?6,?7)",
            &[
                old_id.as_str(),
                machine_a.as_str(),
                store.caller.enrollment_id.as_str(),
                &id(WORKSPACE),
                registered_long_ago,
                registered_long_ago,
                registered_long_ago,
            ],
        )
        .await;

    // Five sessions registered at one instant, a delegate later, and one on machine B.
    let mut same_instant_ids = Vec::new();
    let mut parent = None;
    for index in 0..5_u16 {
        let (session, secret) = registered(
            store
                .apply(
                    Operation::Register(register(&format!("same-instant-{index}"))),
                    100,
                )
                .await
                .unwrap(),
        );
        if index == 0 {
            parent = Some((session.clone(), secret));
        }
        same_instant_ids.push(session);
    }
    let (parent_id, parent_secret) = parent.unwrap();
    let (delegate_id, _) = registered(
        store
            .apply(
                Operation::Register(delegate("delegate", &parent_id, &parent_secret, None)),
                200,
            )
            .await
            .unwrap(),
    );
    let saved_machine = store.caller.machine_id.clone();
    let saved_enrollment = store.caller.enrollment_id.clone();
    store.caller.machine_id = machine_b.clone();
    store.caller.enrollment_id = enrollment_b.clone();
    let (machine_b_session, _) = registered(
        store
            .apply(Operation::Register(register("machine-b")), 150)
            .await
            .unwrap(),
    );
    store.caller.machine_id = saved_machine;
    store.caller.enrollment_id = saved_enrollment;

    // Another organization is refused before any read (R14).
    store.dispatched_reads();
    assert!(matches!(
        store
            .list_sessions(
                &other_org,
                organization_page(SessionListMode::LastThirtyDays, 25),
                500
            )
            .await,
        Err(SessionListError::WrongOrganization)
    ));
    assert!(store.dispatched_reads().is_empty());

    let mut pre_walk_expected: BTreeSet<CentralSessionId> = same_instant_ids.into_iter().collect();
    pre_walk_expected.insert(delegate_id.clone());
    pre_walk_expected.insert(machine_b_session.clone());

    let page1 = store
        .list_sessions(
            &org,
            organization_page(SessionListMode::LastThirtyDays, 2),
            500,
        )
        .await
        .unwrap();
    assert_eq!(page1.sessions.len(), 2);
    assert_eq!(page1.sessions[0].session_id, delegate_id);
    assert_eq!(
        page1.sessions[0].kind,
        SessionKind::Delegate {
            parent: parent_id.clone()
        }
    );
    assert_eq!(
        page1.sessions[0].creator,
        RecordedSessionCreator::Session(parent_id.clone())
    );
    assert_eq!(page1.sessions[1].session_id, machine_b_session);
    let cursor1 = page1.next_cursor.clone().expect("must have page 2");

    // A cursor for another scope or mode is refused before any read.
    store.dispatched_reads();
    for (scope, mode) in [
        (
            SessionListScope::Machine {
                machine_id: machine_a.clone(),
            },
            SessionListMode::LastThirtyDays,
        ),
        (SessionListScope::Organization {}, SessionListMode::All),
    ] {
        assert!(matches!(
            store
                .list_sessions(
                    &org,
                    ListSessionsRequest {
                        scope,
                        mode,
                        page_size: SessionListPageSize::try_from(2).unwrap(),
                        cursor: Some(cursor1.clone()),
                    },
                    500,
                )
                .await,
            Err(SessionListError::CursorMismatch)
        ));
    }
    assert!(store.dispatched_reads().is_empty());

    // Two sessions register during the walk at the same instant as the five.
    let (concurrent_low, _) = registered(
        store
            .apply(Operation::Register(register("concurrent-low")), 100)
            .await
            .unwrap(),
    );
    let (concurrent_high, _) = registered(
        store
            .apply(Operation::Register(register("concurrent-high")), 100)
            .await
            .unwrap(),
    );

    // Finish the walk 5 days later: page 1 anchored the 30-day window.
    let mut seen: Vec<_> = page1
        .sessions
        .iter()
        .map(|s| s.session_id.clone())
        .collect();
    let mut cursor = Some(cursor1);
    while let Some(next) = cursor {
        let page = store
            .list_sessions(
                &org,
                ListSessionsRequest {
                    cursor: Some(next),
                    ..organization_page(SessionListMode::LastThirtyDays, 2)
                },
                500 + 5 * DAY_MS,
            )
            .await
            .unwrap();
        seen.extend(page.sessions.iter().map(|s| s.session_id.clone()));
        cursor = page.next_cursor;
    }
    let unique: BTreeSet<_> = seen.iter().cloned().collect();
    assert_eq!(seen.len(), unique.len(), "a walk never repeats a session");
    for session in &pre_walk_expected {
        assert!(
            unique.contains(session),
            "pre-walk session {session:?} missing"
        );
    }
    assert!(!unique.contains(&old_id));
    assert!(seen.iter().filter(|id| *id == &concurrent_low).count() <= 1);
    assert!(seen.iter().filter(|id| *id == &concurrent_high).count() <= 1);

    // All includes the 31-day-old session; a machine scope only that machine's.
    let all_page = store
        .list_sessions(&org, organization_page(SessionListMode::All, 100), 500)
        .await
        .unwrap();
    assert!(all_page.next_cursor.is_none());
    assert!(all_page.sessions.iter().any(|s| s.session_id == old_id));
    for registered in &pre_walk_expected {
        assert!(
            all_page
                .sessions
                .iter()
                .any(|s| &s.session_id == registered),
            "registered session {registered:?} missing from the all list"
        );
    }
    let b_only = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Machine {
                    machine_id: machine_b.clone(),
                },
                mode: SessionListMode::All,
                page_size: SessionListPageSize::DEFAULT,
                cursor: None,
            },
            500,
        )
        .await
        .unwrap();
    assert_eq!(b_only.sessions.len(), 1);
    assert_eq!(b_only.sessions[0].session_id, machine_b_session);

    // Replacing machine A's enrollment reads its sessions ended at once (R7, D15).
    replace_enrollment(&mut store, "owner", "2026-11-22T10:00:01.000Z").await;
    let after_revoke = store
        .list_sessions(
            &org,
            organization_page(SessionListMode::LastThirtyDays, 100),
            2_000,
        )
        .await
        .unwrap();
    // Presence first, so the state loop below cannot pass over an empty or shrunken list.
    for registered in &pre_walk_expected {
        assert!(
            after_revoke
                .sessions
                .iter()
                .any(|s| &s.session_id == registered),
            "pre-revocation session {registered:?} missing after the enrollment was replaced"
        );
    }
    assert!(
        after_revoke
            .sessions
            .iter()
            .any(|s| s.address.machine_id == machine_a),
        "machine A must still list its ended sessions"
    );
    for session in &after_revoke.sessions {
        if session.address.machine_id == machine_a {
            assert_eq!(
                session.state,
                RegisteredSessionState::Detached { at: time(1_000) }
            );
        } else {
            assert_eq!(session.state, RegisteredSessionState::Active {});
        }
    }
}
