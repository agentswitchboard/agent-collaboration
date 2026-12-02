//! Store counterexamples for replaying a retained pass-on (guard map G46).
//!
//! A pass-on replay is admitted by its caller and intent digest, then the retained answer is
//! checked against the request as it now stands. Each test passes a request on, or passes on a
//! request a person already decided, then rewrites one stored value so that only the guard under
//! test can tell the retained answer and the request disagree.
use approval_request_protocol::{ApprovalDestination, PassOnApprovalReply, PassOnApprovalRequest};
use central_storage::{CorruptReason, StoreFailure};
use fleet_approvals::ApprovalApplyFailure;

use super::{
    approval_atomicity_session::{apply_session, decide, decision, forward},
    native_session_approval_fixture::NativeSessionApprovalFixture,
};

/// Files the retained pass-on under another actor than the parent session.
const RETAINED_BY_ANOTHER_CALLER: &str =
    "UPDATE runtime_request_log SET caller = '019ac19f-aa00-7000-8000-00000000a1ee'";

async fn pass_on(
    fixture: &NativeSessionApprovalFixture,
    input: &PassOnApprovalRequest,
) -> Result<PassOnApprovalReply, ApprovalApplyFailure> {
    let (passed, _) = apply_session(fixture, None, async |store, admitted| {
        store.pass_on_as_session(admitted, input.clone()).await
    })
    .await;
    passed.map(|(proof, (reply, _))| reply.take_fixture_reply(&proof).unwrap())
}

/// The parent passes a fresh request on to People; returns the exact pass-on.
async fn passed_on_to_people(fixture: &NativeSessionApprovalFixture) -> PassOnApprovalRequest {
    let input = forward(&fixture.raise(1).await);
    assert!(matches!(
        pass_on(fixture, &input).await,
        Ok(PassOnApprovalReply::PassedOn { .. })
    ));
    input
}

/// The parent decides the request first, then its pass-on is answered AlreadyDecided.
async fn passed_on_after_a_decision(
    fixture: &NativeSessionApprovalFixture,
) -> PassOnApprovalRequest {
    let raise = fixture.raise(1).await;
    let (decided, _) = apply_session(fixture, None, async |store, admitted| {
        decide(store, admitted, decision(&raise)).await
    })
    .await;
    assert!(
        decided.is_ok(),
        "the session decision must commit: {:?}",
        decided.err()
    );
    let input = forward(&raise);
    assert!(matches!(
        pass_on(fixture, &input).await,
        Ok(PassOnApprovalReply::AlreadyDecided { .. })
    ));
    input
}

async fn retained_answer(fixture: &NativeSessionApprovalFixture) -> Vec<String> {
    fixture
        .store
        .inspect_rows("SELECT answer FROM runtime_request_log")
        .await
}

fn pass_on_answer_is_corrupt(replay: &Result<PassOnApprovalReply, ApprovalApplyFailure>) -> bool {
    matches!(
        replay,
        Err(ApprovalApplyFailure::Store(StoreFailure::Corrupt {
            reason: CorruptReason::BadValue { column },
        })) if column == "runtime_request_log.pass_on_answer"
    )
}

#[tokio::test]
async fn a_pass_on_retained_by_another_caller_is_an_operation_conflict() {
    // Arrange
    let fixture = NativeSessionApprovalFixture::open().await;
    let input = passed_on_to_people(&fixture).await;
    fixture
        .store
        .alter_fixture(RETAINED_BY_ANOTHER_CALLER)
        .await;

    // Act
    let replay = pass_on(&fixture, &input).await;

    // Assert
    assert_eq!(
        replay.ok(),
        Some(PassOnApprovalReply::OperationConflict {}),
        "a pass-on retained by another caller was replayed to the parent"
    );
}

#[tokio::test]
async fn a_retained_pass_on_to_a_session_on_a_people_request_is_corrupt() {
    // Arrange: the request went to People, but the retained answer names a next session.
    let fixture = NativeSessionApprovalFixture::open().await;
    let input = passed_on_to_people(&fixture).await;
    fixture
        .store
        .alter_fixture(
            r#"UPDATE runtime_request_log
               SET answer = json_set(answer, '$.to', json('{"kind":"session","sessionId":"019ac19f-aa00-7000-8000-00000000a1ef"}'))"#,
        )
        .await;
    let stored = retained_answer(&fixture).await;
    assert!(
        stored[0].contains("00000000a1ef"),
        "the counterexample must name a next session: {stored:?}"
    );

    // Act
    let replay = pass_on(&fixture, &input).await;

    // Assert
    assert!(
        pass_on_answer_is_corrupt(&replay),
        "a pass-on retained to a session was replayed for a request passed on to People: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_pass_on_naming_another_next_session_is_corrupt() {
    // Arrange: the parent passed the request on to its own parent, but the retained answer
    // names another next session.
    let fixture = NativeSessionApprovalFixture::open_with_grandparent().await;
    let input = forward(&fixture.raise(1).await);
    assert!(matches!(
        pass_on(&fixture, &input).await,
        Ok(PassOnApprovalReply::PassedOn {
            to: ApprovalDestination::Session { .. }
        })
    ));
    fixture
        .store
        .alter_fixture(
            "UPDATE runtime_request_log
             SET answer = json_set(answer, '$.to.sessionId', '019ac19f-aa00-7000-8000-00000000a1ef')",
        )
        .await;
    let stored = retained_answer(&fixture).await;
    assert!(
        stored[0].contains("00000000a1ef"),
        "the counterexample must name another next session: {stored:?}"
    );

    // Act
    let replay = pass_on(&fixture, &input).await;

    // Assert
    assert!(
        pass_on_answer_is_corrupt(&replay),
        "a pass-on retained to another next session was replayed: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_not_visible_pass_on_is_corrupt() {
    // Arrange
    let fixture = NativeSessionApprovalFixture::open().await;
    let input = passed_on_to_people(&fixture).await;
    fixture
        .store
        .alter_fixture(r#"UPDATE runtime_request_log SET answer = '{"kind":"notVisible"}'"#)
        .await;

    // Act
    let replay = pass_on(&fixture, &input).await;

    // Assert
    assert!(
        pass_on_answer_is_corrupt(&replay),
        "a retained not-visible pass-on was replayed: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_already_decided_pass_on_at_another_time_is_corrupt() {
    // Arrange
    let fixture = NativeSessionApprovalFixture::open().await;
    let input = passed_on_after_a_decision(&fixture).await;
    fixture
        .store
        .alter_fixture(
            "UPDATE runtime_request_log SET answer = json_set(answer, '$.at', '2001-01-01T00:00:00.000Z')
             WHERE json_extract(answer, '$.kind') = 'alreadyDecided'",
        )
        .await;
    let stored = retained_answer(&fixture).await;
    assert!(
        stored.iter().any(|answer| answer.contains("2001-01-01")),
        "the counterexample must move the retained decision time: {stored:?}"
    );

    // Act
    let replay = pass_on(&fixture, &input).await;

    // Assert
    assert!(
        pass_on_answer_is_corrupt(&replay),
        "an already-decided pass-on was replayed at another decision time: {replay:?}"
    );
}

#[tokio::test]
async fn a_retained_already_decided_pass_on_by_another_giver_is_corrupt() {
    // Arrange
    let fixture = NativeSessionApprovalFixture::open().await;
    let input = passed_on_after_a_decision(&fixture).await;
    fixture
        .store
        .alter_fixture(
            r#"UPDATE runtime_request_log
               SET answer = json_set(answer, '$.by',
                   json('{"kind":"person","personId":"019ac19f-aa00-7000-8000-00000000000c"}'))
               WHERE json_extract(answer, '$.kind') = 'alreadyDecided'"#,
        )
        .await;
    let stored = retained_answer(&fixture).await;
    assert!(
        stored.iter().any(|answer| answer.contains("00000000000c")),
        "the counterexample must name another giver: {stored:?}"
    );

    // Act
    let replay = pass_on(&fixture, &input).await;

    // Assert
    assert!(
        pass_on_answer_is_corrupt(&replay),
        "an already-decided pass-on was replayed for another giver: {replay:?}"
    );
}
