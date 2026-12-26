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

#[path = "session_list_time_test.rs"]
mod stored_time;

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
async fn list_refills_past_damaged_delegates_and_missing_enrollments_but_actions_refuse() {
    use super::session_requests::fixture_address;
    use central_storage::StoreFailure;
    use fleet_actor_identity::{RevokeSessionTarget, SessionServiceError};
    let mut store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let (parent, secret) = registered(
        store
            .apply(Operation::Register(register("parent")), 0)
            .await
            .unwrap(),
    );
    let child = registered(
        store
            .apply(
                Operation::Register(delegate("child", &parent, &secret, None)),
                1,
            )
            .await
            .unwrap(),
    )
    .0;
    let mut ids = vec![];
    for (at, name) in [(2, "unenrolled"), (3, "damaged"), (4, "newest")] {
        ids.push(
            registered(
                store
                    .apply(Operation::Register(register(name)), at)
                    .await
                    .unwrap(),
            )
            .0,
        );
    }
    store
        .execute(
            "DELETE FROM actor_delegates WHERE delegate_session_id=?",
            &[child.as_str()],
        )
        .await;
    store
        .execute(
            "UPDATE actor_machine_sessions SET current_enrollment_id=? WHERE central_session_id=?",
            &[&id(999), ids[0].as_str()],
        )
        .await;
    store
        .execute(
            "UPDATE actor_machine_sessions SET attachment_generation='invalid' WHERE central_session_id=?",
            &[ids[1].as_str()],
        )
        .await;

    for scope in [
        SessionListScope::Organization {},
        SessionListScope::Machine {
            machine_id: store.caller.machine_id.clone(),
        },
    ] {
        let mut request = organization_page(SessionListMode::All, 2);
        request.scope = scope;
        let page = store.list_sessions(&org, request, 5).await.unwrap();
        let listed: Vec<_> = page.sessions.iter().map(|row| &row.session_id).collect();
        assert_eq!(listed, [&ids[2], &parent]);
        assert!(page.next_cursor.is_none());
        assert_eq!(page.skipped.count(), 3);
        assert_eq!(
            page.skipped.ids(),
            [ids[1].as_str(), ids[0].as_str(), child.as_str()]
        );
    }

    for (name, bad) in [
        ("damaged", &ids[1]),
        ("child", &child),
        ("unenrolled", &ids[0]),
    ] {
        let address = fixture_address(&store.caller.machine_id, name);
        assert!(matches!(
            store.lookup_by_id(&org, bad).await,
            Err(StoreFailure::Corrupt { .. })
        ));
        assert!(matches!(
            store.lookup_by_address(&org, &address).await,
            Err(StoreFailure::Corrupt { .. })
        ));
        assert!(matches!(
            store.recipient_standing(&address).await,
            Err(StoreFailure::Corrupt { .. })
        ));
        let target = RevokeSessionTarget::CentralId {
            session_id: bad.clone(),
        };
        assert!(matches!(
            store.revoke(&org, target, 6).await,
            Err(SessionServiceError::Store(StoreFailure::Corrupt { .. }))
        ));
    }
}

#[tokio::test]
async fn registered_list_refills_a_full_bad_page_in_one_read_and_caches_enrollment() {
    let mut store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let mut ids = Vec::new();
    for at in 0..6 {
        let request = register(&format!("budget-{at}"));
        ids.push(registered(store.apply(Operation::Register(request), at).await.unwrap()).0);
    }
    let request = organization_page(SessionListMode::All, 2);
    store.dispatched_reads();
    let clean = store.list_sessions(&org, request.clone(), 7).await.unwrap();
    assert_eq!(clean.skipped.count(), 0);
    assert_eq!(clean.sessions.len(), 2);
    assert_eq!(
        store.dispatched_reads().len(),
        2,
        "one page plus one enrollment"
    );

    for bad in &ids[3..] {
        store.execute("UPDATE actor_machine_sessions SET agent_program='invalid' WHERE central_session_id=?", &[bad.as_str()]).await;
    }
    let page = store.list_sessions(&org, request, 7).await.unwrap();
    assert_eq!(page.skipped.count(), 3);
    assert_eq!(page.sessions[0].session_id, ids[2]);
    assert_eq!(page.next_cursor.unwrap().last_session_id, ids[1]);
    assert_eq!(
        store.dispatched_reads().len(),
        3,
        "one additional full read"
    );
}

#[tokio::test]
async fn undecided_enrollment_on_lookahead_can_leave_an_empty_terminal_page() {
    let mut store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let old = registered(
        store
            .apply(Operation::Register(register("old")), 0)
            .await
            .unwrap(),
    )
    .0;
    let newest = registered(
        store
            .apply(Operation::Register(register("new")), 1)
            .await
            .unwrap(),
    )
    .0;
    store
        .execute(
            "UPDATE actor_machine_sessions SET current_enrollment_id=? WHERE central_session_id=?",
            &[&id(999), old.as_str()],
        )
        .await;
    let mut request = organization_page(SessionListMode::All, 1);
    store.dispatched_reads();
    let page = store.list_sessions(&org, request.clone(), 2).await.unwrap();
    assert_eq!(store.dispatched_reads().len(), 2);
    assert_eq!(page.skipped.count(), 0);
    assert_eq!(page.next_cursor.as_ref().unwrap().last_session_id, newest);
    request.cursor = page.next_cursor;
    let tail = store.list_sessions(&org, request, 2).await.unwrap();
    assert!(tail.sessions.is_empty());
    assert!(tail.next_cursor.is_none());
    assert_eq!(tail.skipped.ids(), [old.as_str()]);
}

#[tokio::test]
async fn ended_since_walks_across_consecutive_bad_pages_without_losing_the_cursor() {
    use super::{
        fixtures::{FIXED_TIME, Receipt},
        lifecycle::{end_by_address, ended_since},
    };
    use fleet_actor_identity::SessionCallOutcome;
    let mut store = SessionStoreFixture::new().await;
    let mut ids = Vec::new();
    for n in 0..12 {
        let name = format!("ending-{n}");
        let (id, _) = registered(
            store
                .apply(Operation::Register(register(&name)), 0)
                .await
                .unwrap(),
        );
        store.apply(end_by_address(&name), n + 1).await.unwrap();
        ids.push(id);
    }
    store.dispatched_reads();
    let call = || ended_since(FIXED_TIME, None, 2);
    store.apply(call(), 20).await.unwrap();
    // Three link-authority projections, one enrollment check, one page.
    assert_eq!(store.dispatched_reads().len(), 5);
    for id in &ids[..3] {
        store
            .execute(
                "UPDATE actor_machine_sessions SET settled_cause=NULL WHERE central_session_id=?",
                &[id.as_str()],
            )
            .await;
    }
    let Receipt::EndedSince(SessionCallOutcome::Answered(page)) =
        store.apply(call(), 20).await.unwrap()
    else {
        panic!("expected refilled page")
    };
    assert_eq!(page.sessions[0].central_session_id, ids[3]);
    assert_eq!(store.dispatched_reads().len(), 6);

    for index in [3, 4, 5, 6, 8, 11] {
        store
            .execute(
                "UPDATE actor_machine_sessions SET settled_cause='bad' WHERE central_session_id=?",
                &[ids[index].as_str()],
            )
            .await;
    }
    let Receipt::EndedSince(SessionCallOutcome::Answered(page)) =
        store.apply(call(), 20).await.unwrap()
    else {
        panic!("expected first page")
    };
    assert_eq!(
        page.sessions
            .iter()
            .map(|s| &s.central_session_id)
            .collect::<Vec<_>>(),
        [&ids[7], &ids[9]]
    );
    let cursor = page.next.unwrap();
    assert_eq!(cursor.after, ids[9]);
    let next = ended_since(cursor.since.as_str(), Some(&cursor.after), 2);
    let Receipt::EndedSince(SessionCallOutcome::Answered(tail)) =
        store.apply(next, 20).await.unwrap()
    else {
        panic!("expected last page")
    };
    assert_eq!(tail.sessions.len(), 1);
    assert_eq!(tail.sessions[0].central_session_id, ids[10]);
    assert!(tail.next.is_none());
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
