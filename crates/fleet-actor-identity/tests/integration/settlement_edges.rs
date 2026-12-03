//! Endings at the edges: central's clock moved back behind a registration,
//! and ended-since pages that reach their byte budget before their row limit.
use fleet_actor_identity::{
    RegisteredSessionState, RevokeSessionReply, RevokeSessionTarget, SessionCallOutcome,
};
use fleet_identity_protocol::{
    EndFleetSessionReply, EndedSessionCause, EndedSessionsCursor, SessionSettlement,
};

use super::fixtures::{Operation, Receipt, SessionStoreFixture, register, registered};
use super::lifecycle::{end_by_address, end_by_id, ended_since};
use super::session_requests::fixture_address;

/// The first ending after central's clock moved back is stored at the
/// registration, and every later read decodes it (the row requires an ending
/// no earlier than its registration).
#[tokio::test]
async fn a_first_settlement_after_the_clock_moved_back_is_stored_at_the_registration() {
    // Arrange: both sessions register at +60 s; the clock then reads +0 s.
    let mut store = SessionStoreFixture::new().await;
    let (ended, _) = registered(
        store
            .apply(Operation::Register(register("ended")), 60_000)
            .await
            .unwrap(),
    );
    let (revoked, _) = registered(
        store
            .apply(Operation::Register(register("revoked")), 60_000)
            .await
            .unwrap(),
    );
    let organization = store.organization_id().clone();

    // Act
    let first_end = store.apply(end_by_address("ended"), 0).await.unwrap();
    let first_revoke = store
        .revoke(
            &organization,
            RevokeSessionTarget::CentralId {
                session_id: revoked.clone(),
            },
            0,
        )
        .await
        .unwrap();
    let repeated = store.apply(end_by_id(&ended), 1).await.unwrap();
    let listed = store
        .apply(ended_since("2026-11-22T10:00:00.000Z", None, 100), 1)
        .await
        .unwrap();

    // Assert
    let at_registration = |cause| SessionSettlement::Ended {
        cause,
        time: "2026-11-22T10:01:00.000Z".to_owned().try_into().unwrap(),
    };
    assert_eq!(
        first_end,
        Receipt::End(SessionCallOutcome::Answered(
            EndFleetSessionReply::Settled {
                central_session_id: ended.clone(),
                address: fixture_address(&store.caller.machine_id, "ended"),
                settlement: at_registration(EndedSessionCause::EndedForGood {}),
            }
        ))
    );
    assert_eq!(
        first_revoke,
        SessionCallOutcome::Answered(RevokeSessionReply::Settled {
            session_id: revoked.clone(),
            machine_id: store.caller.machine_id.clone(),
            settlement: at_registration(EndedSessionCause::Revoked {}),
        })
    );
    assert_eq!(
        repeated,
        Receipt::End(SessionCallOutcome::Answered(
            EndFleetSessionReply::AlreadySettled {
                central_session_id: ended.clone(),
                address: fixture_address(&store.caller.machine_id, "ended"),
                settlement: at_registration(EndedSessionCause::EndedForGood {}),
            }
        ))
    );
    for session in [&ended, &revoked] {
        let record = store
            .lookup_by_id(&organization, session)
            .await
            .unwrap()
            .unwrap();
        assert!(matches!(record.state, RegisteredSessionState::Ended { .. }));
    }
    let Receipt::EndedSince(SessionCallOutcome::Answered(page)) = listed else {
        panic!("expected a page");
    };
    assert_eq!(page.sessions.len(), 2);
}

/// A page also stops at its byte budget, well before its row limit, and its
/// cursor carries the walk on with nothing repeated or skipped.
#[tokio::test]
async fn ended_since_pages_stop_at_their_byte_budget_and_still_walk_every_ending() {
    // Arrange: five endings whose agent ids are 4,096 bytes that JSON
    // escapes to six bytes each.
    let mut store = SessionStoreFixture::new().await;
    let mut expected = Vec::new();
    for ordinal in 0..5_u8 {
        let mut agent = "\u{1}".repeat(4_095);
        agent.push(char::from(b'a' + ordinal));
        registered(
            store
                .apply(Operation::Register(register(&agent)), 0)
                .await
                .unwrap(),
        );
        store.apply(end_by_address(&agent), 1).await.unwrap();
        expected.push(agent);
    }
    store.limit_page_bytes(60_000);

    // Act
    let mut walked = Vec::new();
    let mut page_sizes = Vec::new();
    let mut question = ended_since("2026-11-22T10:00:00.000Z", None, 100);
    loop {
        let Receipt::EndedSince(SessionCallOutcome::Answered(page)) =
            store.apply(question, 2).await.unwrap()
        else {
            panic!("expected a page");
        };
        page_sizes.push(page.sessions.len());
        walked.extend(
            page.sessions
                .iter()
                .map(|ended| ended.agent_session_id.as_str().to_owned()),
        );
        let Some(EndedSessionsCursor { since, after }) = page.next else {
            break;
        };
        question = ended_since(since.as_str(), Some(&after), 100);
    }

    // Assert: about 24.6 KB per ending, so at most two per 60 KB page.
    assert!(
        page_sizes.iter().all(|size| (1..=2).contains(size)),
        "{page_sizes:?}"
    );
    walked.sort();
    expected.sort();
    assert_eq!(walked, expected);
}
