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
