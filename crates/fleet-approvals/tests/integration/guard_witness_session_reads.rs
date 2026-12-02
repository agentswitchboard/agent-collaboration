//! Store counterexamples for a parent session's reads (guard map G55, G56).
//!
//! A session's page reports a next page only when it read more than a page, and a single
//! read that times out its waiting request reports that it changed the store.
use approval_request_protocol::ListApprovalsForSessionReply;
use fleet_approvals::SessionReadApply;

use super::{
    approval_atomicity_session::apply_session, fixtures::HOUR,
    native_session_approval_fixture::NativeSessionApprovalFixture,
};

#[tokio::test]
async fn a_session_page_with_room_to_spare_reports_no_next_page() {
    // Arrange
    let fixture = NativeSessionApprovalFixture::open().await;
    fixture.raise(1).await;

    // Act
    let (listed, _) = apply_session(&fixture, None, async |store, admitted| {
        store.list_for_session(admitted, None).await
    })
    .await;

    // Assert
    let (proof, (reply, _)) = listed.unwrap();
    let ListApprovalsForSessionReply::Page { items, next } =
        reply.take_fixture_reply(&proof).unwrap();
    assert_eq!(items.len(), 1);
    assert!(
        next.is_none(),
        "a session page with room to spare reported a next page: {next:?}"
    );
}

#[tokio::test]
async fn a_raise_from_a_session_with_a_recorded_parent_reaches_that_parent() {
    // Arrange and act: the fixture's requester has the parent session on record.
    let fixture = NativeSessionApprovalFixture::open().await;
    fixture.raise(1).await;
    let (listed, _) = apply_session(&fixture, None, async |store, admitted| {
        store.list_for_session(admitted, None).await
    })
    .await;

    // Assert
    let (proof, (reply, _)) = listed.unwrap();
    let ListApprovalsForSessionReply::Page { items, .. } =
        reply.take_fixture_reply(&proof).unwrap();
    assert_eq!(
        items.len(),
        1,
        "a raise from a session with a recorded parent did not reach that parent"
    );
}

/// The session decides `request` with option 5, whose retained lifetime needs a person.
async fn decide_needing_a_person(
    fixture: &NativeSessionApprovalFixture,
    request: &approval_request_protocol::ApprovalRequestId,
) -> fleet_approvals::SessionDecisionApply {
    let input = approval_request_protocol::DecideApprovalAsSessionRequest {
        request_id: request.clone(),
        operation_id: super::fixtures::operation_id(101),
        value: super::fixtures::answer(5),
    };
    let (decided, _) = apply_session(fixture, None, async |store, admitted| {
        store.decide_as_session(admitted, input.clone()).await
    })
    .await;
    let (_, (applied, _)) = decided.unwrap();
    applied
}

#[tokio::test]
async fn a_late_decision_needing_a_person_times_out_instead() {
    // Arrange: before the deadline this answer needs a person.
    let early = NativeSessionApprovalFixture::open().await;
    let early_request = early.raise(1).await;
    assert!(matches!(
        decide_needing_a_person(&early, &early_request).await,
        fleet_approvals::SessionDecisionApply::PersonRequired
    ));
    let late = NativeSessionApprovalFixture::open().await;
    let late_request = late.raise(1).await;
    late.store.clock.set_millis(HOUR);

    // Act
    let applied = decide_needing_a_person(&late, &late_request).await;

    // Assert
    assert!(
        matches!(applied, fleet_approvals::SessionDecisionApply::Reply(_)),
        "a late decision needing a person asked for a person instead of timing out"
    );
}

#[tokio::test]
async fn a_session_read_that_times_out_its_request_reports_a_change() {
    // Arrange: the request's deadline has passed.
    let fixture = NativeSessionApprovalFixture::open().await;
    let request = fixture.raise(1).await;
    fixture.store.clock.set_millis(HOUR);

    // Act
    let (read, _) = apply_session(&fixture, None, async |store, admitted| {
        store.read_for_session(admitted, &request).await
    })
    .await;

    // Assert
    let (_, (applied, _)) = read.unwrap();
    assert!(
        matches!(applied, SessionReadApply::Applied(_)),
        "a session read that timed out its request reported no change"
    );
}
