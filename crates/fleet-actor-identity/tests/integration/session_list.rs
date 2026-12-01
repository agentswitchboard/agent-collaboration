use std::collections::BTreeSet;

use fleet_actor_identity::{
    BoundSessionState, ListSessionsRequest, RecordedSessionCreator, RevokeSessionTarget,
    SessionListError, SessionListMode, SessionListPageSize, SessionListScope,
};
use fleet_identity_protocol::{
    BindFleetSession, CreateSessionKind, EndedSessionCause, EnrollmentId, OrganizationId,
    PresentedSessionSecret, SessionCreator,
};
use sqlx::Connection;
use workspace_ids::{CentralSessionId, MachineId};

use super::{
    enrollment_endings::replace_enrollment,
    fixtures::{Operation, SessionStoreFixture, create, id, reservation, time},
};

const DAY_MS: i64 = 24 * 60 * 60 * 1_000;

#[tokio::test]
async fn list_sessions_enforces_window_cursor_ties_concurrent_binds_delegates_and_revocation() {
    let mut store = SessionStoreFixture::new().await;
    let org = store.organization_id().clone();
    let other_org: OrganizationId = id(701).try_into().unwrap();
    let machine_a = store.caller.machine_id.clone();

    // Add a second machine in the same organization.
    let machine_b: MachineId = id(20).parse().unwrap();
    let enrollment_b: EnrollmentId = id(21).try_into().unwrap();
    store.add_machine(&machine_b, &enrollment_b, 22).await;

    // 1. Seed a 31-day-old bound session directly (bound_at < reserved_until) so we can verify R8's 30-day window.
    let old_id: CentralSessionId = id(50).parse().unwrap();
    let mut connection = store.open().await;
    sqlx::query("INSERT INTO actor_identities (actor_id,actor_kind,created_at,updated_at) VALUES (?,'session',?,?)")
        .bind(old_id.as_str()).bind("2026-10-22T09:59:59.000Z").bind("2026-10-22T09:59:59.000Z")
        .execute(&mut connection).await.unwrap();
    sqlx::query("INSERT INTO actor_sessions (actor_id,machine_id,enrollment_id,harness_session_id,create_operation_id,create_contents_digest,create_attempt,agent_program,session_kind,creator_kind,secret_hash,session_state,reserved_until,bound_at,created_at,updated_at) VALUES (?,?,?,'old-31d',?,'AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA',1,'codex','ordinary','operator','AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA','active','2026-10-22T10:10:00.000Z','2026-10-22T09:59:59.000Z','2026-10-22T09:59:59.000Z','2026-10-22T09:59:59.000Z')")
        .bind(old_id.as_str()).bind(machine_a.as_str()).bind(store.caller.enrollment_id.as_str())
        .bind(id(51)).execute(&mut connection).await.unwrap();
    connection.close().await.unwrap();

    // 2. Create one Reserved and one Abandoned session — neither may ever appear in list_sessions (R8, R16).
    let (still_reserved_id, _) = reservation(
        store
            .apply(Operation::Create(create(60, 1)), 0)
            .await
            .unwrap(),
    );
    let (abandoned_id, _) = reservation(
        store
            .apply(Operation::Create(create(61, 1)), 0)
            .await
            .unwrap(),
    );
    store
        .revoke(
            &org,
            RevokeSessionTarget::CentralId {
                session_id: abandoned_id.clone(),
            },
            1,
        )
        .await
        .unwrap();

    // 3. Create 5 sessions bound at the exact same timestamp (t = 100ms), plus 1 reserved before page 1
    //    that will be bound mid-walk at the SAME timestamp (t = 100ms), plus 1 delegate on machine A,
    //    plus 1 session on machine B.
    let (concurrent_low_id, concurrent_low_secret) = reservation(
        store
            .apply(Operation::Create(create(62, 1)), 10)
            .await
            .unwrap(),
    );
    let mut same_instant_ids = Vec::new();
    let mut parent_for_delegate = None;
    for i in 0..5_u16 {
        let (sid, secret) = reservation(
            store
                .apply(Operation::Create(create(70 + i, 1)), 10)
                .await
                .unwrap(),
        );
        store
            .apply(
                Operation::Bind(BindFleetSession {
                    session_id: sid.clone(),
                    harness_session_id: format!("same-instant-{i}").parse().unwrap(),
                    secret: secret.clone(),
                }),
                100,
            )
            .await
            .unwrap();
        if i == 0 {
            parent_for_delegate = Some((sid.clone(), secret));
        }
        same_instant_ids.push(sid);
    }
    let (concurrent_high_id, concurrent_high_secret) = reservation(
        store
            .apply(Operation::Create(create(63, 1)), 10)
            .await
            .unwrap(),
    );

    // Delegate bound at t = 200ms.
    let (parent_id, parent_secret) = parent_for_delegate.unwrap();
    let mut del_req = create(80, 1);
    del_req.creator = SessionCreator::Session {
        session_id: parent_id.clone(),
        presented: PresentedSessionSecret::Secret {
            secret: parent_secret,
        },
    };
    del_req.session_kind = CreateSessionKind::Delegate {
        parent: parent_id.clone(),
    };
    let (delegate_id, delegate_secret) =
        reservation(store.apply(Operation::Create(del_req), 150).await.unwrap());
    store
        .apply(
            Operation::Bind(BindFleetSession {
                session_id: delegate_id.clone(),
                harness_session_id: "delegate-addr".parse().unwrap(),
                secret: delegate_secret,
            }),
            200,
        )
        .await
        .unwrap();

    // Machine B session bound at t = 150ms.
    let saved_machine = store.caller.machine_id.clone();
    let saved_enrollment = store.caller.enrollment_id.clone();
    store.caller.machine_id = machine_b.clone();
    store.caller.enrollment_id = enrollment_b.clone();
    let (machine_b_session, machine_b_secret) = reservation(
        store
            .apply(Operation::Create(create(90, 1)), 110)
            .await
            .unwrap(),
    );
    store
        .apply(
            Operation::Bind(BindFleetSession {
                session_id: machine_b_session.clone(),
                harness_session_id: "machine-b-addr".parse().unwrap(),
                secret: machine_b_secret,
            }),
            150,
        )
        .await
        .unwrap();
    store.caller.machine_id = saved_machine;
    store.caller.enrollment_id = saved_enrollment;

    // Wrong organization refused with 0 DB reads (R14).
    store.dispatched_reads();
    assert!(matches!(
        store
            .list_sessions(
                &other_org,
                ListSessionsRequest {
                    scope: SessionListScope::Organization {},
                    mode: SessionListMode::LastThirtyDays,
                    page_size: SessionListPageSize::DEFAULT,
                    cursor: None,
                },
                500,
            )
            .await,
        Err(SessionListError::WrongOrganization)
    ));
    assert!(store.dispatched_reads().is_empty());

    // Walk org default list (page size 2) while binding BOTH concurrent_low_id and concurrent_high_id
    // at the exact same clock value (100ms) between page 1 and page 2!
    let mut pre_walk_expected: BTreeSet<CentralSessionId> = same_instant_ids.into_iter().collect();
    pre_walk_expected.insert(delegate_id.clone());
    pre_walk_expected.insert(machine_b_session.clone());

    let page1 = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Organization {},
                mode: SessionListMode::LastThirtyDays,
                page_size: SessionListPageSize::try_from(2).unwrap(),
                cursor: None,
            },
            500,
        )
        .await
        .unwrap();
    assert_eq!(page1.sessions.len(), 2);
    assert_eq!(page1.sessions[0].session_id, delegate_id);
    assert_eq!(
        page1.sessions[0].kind,
        CreateSessionKind::Delegate {
            parent: parent_id.clone()
        }
    );
    assert_eq!(
        page1.sessions[0].creator,
        RecordedSessionCreator::Session(parent_id.clone())
    );
    assert_eq!(page1.sessions[1].session_id, machine_b_session);
    let cursor1 = page1.next_cursor.clone().expect("must have page 2");

    // Cursor mismatch checks (scope mismatch & mode mismatch) return CursorMismatch with 0 reads.
    store.dispatched_reads();
    assert!(matches!(
        store
            .list_sessions(
                &org,
                ListSessionsRequest {
                    scope: SessionListScope::Machine {
                        machine_id: machine_a.clone()
                    },
                    mode: SessionListMode::LastThirtyDays,
                    page_size: SessionListPageSize::try_from(2).unwrap(),
                    cursor: Some(cursor1.clone()),
                },
                500,
            )
            .await,
        Err(SessionListError::CursorMismatch)
    ));
    assert!(matches!(
        store
            .list_sessions(
                &org,
                ListSessionsRequest {
                    scope: SessionListScope::Organization {},
                    mode: SessionListMode::All,
                    page_size: SessionListPageSize::try_from(2).unwrap(),
                    cursor: Some(cursor1.clone()),
                },
                500,
            )
            .await,
        Err(SessionListError::CursorMismatch)
    ));
    assert!(store.dispatched_reads().is_empty());

    // Bind concurrent sessions at t = 100ms DURING the walk!
    store
        .apply(
            Operation::Bind(BindFleetSession {
                session_id: concurrent_low_id.clone(),
                harness_session_id: "concurrent-low".parse().unwrap(),
                secret: concurrent_low_secret,
            }),
            100,
        )
        .await
        .unwrap();
    store
        .apply(
            Operation::Bind(BindFleetSession {
                session_id: concurrent_high_id.clone(),
                harness_session_id: "concurrent-high".parse().unwrap(),
                secret: concurrent_high_secret,
            }),
            100,
        )
        .await
        .unwrap();

    // Finish the walk, even advancing `now` by 5 days to prove page 1 anchored the 30-day window.
    let mut seen = Vec::new();
    seen.extend(page1.sessions.iter().map(|s| s.session_id.clone()));
    let mut cursor = Some(cursor1);
    while let Some(next) = cursor {
        let page = store
            .list_sessions(
                &org,
                ListSessionsRequest {
                    scope: SessionListScope::Organization {},
                    mode: SessionListMode::LastThirtyDays,
                    page_size: SessionListPageSize::try_from(2).unwrap(),
                    cursor: Some(next),
                },
                500 + 5 * DAY_MS,
            )
            .await
            .unwrap();
        seen.extend(page.sessions.iter().map(|s| s.session_id.clone()));
        cursor = page.next_cursor;
    }

    // No duplicates anywhere in the walk.
    let unique: BTreeSet<_> = seen.iter().cloned().collect();
    assert_eq!(
        seen.len(),
        unique.len(),
        "walk must never return duplicates"
    );
    // Every pre-walk bound session appeared exactly once.
    for id in &pre_walk_expected {
        assert!(unique.contains(id), "pre-walk session {id:?} missing");
    }
    // 31-day-old session is absent from default list.
    assert!(!unique.contains(&old_id));
    // Unbound records are never listed (R8): the Reserved and the Abandoned session stay out.
    for unbound in [&still_reserved_id, &abandoned_id] {
        assert!(
            !unique.contains(unbound),
            "unbound session {unbound:?} was listed by the default walk"
        );
    }
    // Concurrent sessions appeared at most once (each <= 1, already enforced by unique check).
    assert!(seen.iter().filter(|id| *id == &concurrent_low_id).count() <= 1);
    assert!(seen.iter().filter(|id| *id == &concurrent_high_id).count() <= 1);

    // Mode::All DOES include the 31-day-old session.
    let all_page = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Organization {},
                mode: SessionListMode::All,
                page_size: SessionListPageSize::MAX,
                cursor: None,
            },
            500,
        )
        .await
        .unwrap();
    assert!(all_page.next_cursor.is_none());
    assert!(all_page.sessions.iter().any(|s| s.session_id == old_id));
    // Mode::All lists every bound session on the same machines but still no unbound record (R8).
    for bound in &pre_walk_expected {
        assert!(
            all_page.sessions.iter().any(|s| &s.session_id == bound),
            "bound session {bound:?} missing from the all list"
        );
    }
    for unbound in [&still_reserved_id, &abandoned_id] {
        assert!(
            all_page.sessions.iter().all(|s| &s.session_id != unbound),
            "unbound session {unbound:?} was listed by the all list"
        );
    }
    // Machine B scope returns ONLY machine B's session.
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

    // Replace machine A's enrollment — list_sessions immediately reads machine A's sessions as
    // Ended(MachineRevoked) via read_at without any batch sweep, while machine B stays Active (R7, D15).
    replace_enrollment(&mut store, "owner", "2026-11-22T10:00:01.000Z").await;
    let after_revoke = store
        .list_sessions(
            &org,
            ListSessionsRequest {
                scope: SessionListScope::Organization {},
                mode: SessionListMode::LastThirtyDays,
                page_size: SessionListPageSize::MAX,
                cursor: None,
            },
            2_000,
        )
        .await
        .unwrap();
    // Presence first, so the state loop below cannot pass over an empty or shrunken list.
    for bound in &pre_walk_expected {
        assert!(
            after_revoke.sessions.iter().any(|s| &s.session_id == bound),
            "pre-revocation session {bound:?} missing after the enrollment was replaced"
        );
    }
    let machine_a_listed = after_revoke
        .sessions
        .iter()
        .filter(|s| s.address.machine_id == machine_a)
        .count();
    assert!(
        machine_a_listed > 0,
        "machine A must still list its ended sessions"
    );
    for session in &after_revoke.sessions {
        if session.address.machine_id == machine_a {
            assert_eq!(
                session.state,
                BoundSessionState::Ended {
                    cause: EndedSessionCause::MachineRevoked {},
                    at: time(1_000),
                }
            );
        } else {
            assert_eq!(session.state, BoundSessionState::Active {});
        }
    }
}
