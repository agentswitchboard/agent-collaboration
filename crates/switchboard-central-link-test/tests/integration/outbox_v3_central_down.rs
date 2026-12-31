//! V3 / R7 against a real Tokio Central: a command that does not go through the outbox is
//! answered by Central at once, or refused as "central unavailable" when nothing left the Mac,
//! and a refused command is never sent later.

use router_clock::ClockNow as _;
use std::{sync::Arc, time::Duration};

use central_link_protocol::{ReplyPayload, RequestScope, RequestStatusQuery};
use collaboration_central_tokio::test_support::start_machine_link_fixture;
use router_clock::{ManualClock, RuntimeClock};
use runtime_primitives::Clock;
use switchboard_message_custody::{
    custody_status::CustodyRequestStatus,
    custody_submission::{Submission, SubmissionPayload, SubmitRefusal},
    flush_marks::next_mark_after,
};
use switchboard_message_system::{
    CloseReport, MessageSystemStatus,
    test_support::{EPOCH, KnownRecipient},
};
use workspace_ids::RequestId;
use workspace_model::{
    Caller,
    central_mail::{
        CentralMailAnswer, CentralMailOperation, CentralMailRequest, CentralMailResult,
        NoticeCadence,
    },
};

use super::{
    message_unit_fixture::{enroll_mac, start_mac},
    quiet_link_clock::advance_quietly,
};

fn request(tail: u16) -> RequestId {
    format!("019f0000-0000-7000-8000-00000000{tail:04x}")
        .parse()
        .unwrap()
}

fn set_cadence(request_id: RequestId, cadence: NoticeCadence) -> SubmissionPayload {
    SubmissionPayload::Mail(CentralMailRequest {
        request_id,
        operation: CentralMailOperation::SetNoticeCadence { cadence },
    })
}

fn status_query(request_id: RequestId) -> RequestStatusQuery {
    RequestStatusQuery {
        request_id,
        scope: RequestScope::Organization,
    }
}

#[tokio::test]
async fn v3_r7_a_command_while_central_is_down_is_refused_at_once_and_never_sent_later() {
    // Arrange: a connected Mac whose command Central answers while it is up.
    let clock = Arc::new(ManualClock::new(EPOCH.parse().unwrap()));
    let mut central = start_machine_link_fixture(clock.clone()).await.unwrap();
    let mac = enroll_mac(&central, "v3-r7-sender", request(0xd171)).await;
    let mut running = start_mac(
        &mac,
        &central,
        Arc::new(KnownRecipient(mac.address.session_id.clone())),
        None,
        &[],
    )
    .await;
    let custody = running.front.custody().unwrap();
    let caller = Caller::Session(mac.address.clone());
    let answered_while_up = custody
        .submit(
            caller.clone(),
            set_cadence(request(0xd172), NoticeCadence::M15),
        )
        .await;
    let mut status = running.system.status();

    // Act: Central's link goes down; the command is submitted before the clock moves.
    central.interrupt_link().await.unwrap();
    drop(
        status
            .wait_for(|found| found.status != MessageSystemStatus::Connected)
            .await
            .unwrap(),
    );
    let asked_at = clock.monotonic_now();
    let refused = custody
        .submit(
            caller.clone(),
            set_cadence(request(0xd173), NoticeCadence::M15),
        )
        .await;
    let answered_at = clock.monotonic_now();

    // Central comes back, and two minute marks pass on the reconnected link.
    let next_dial = clock.monotonic_now().after(Duration::from_secs(1));
    clock.not_due_check_now(next_dial).await;
    central.resume_link().await.unwrap();
    clock.advance(Duration::from_secs(1)).unwrap();
    drop(
        status
            .wait_for(|found| found.status == MessageSystemStatus::Connected)
            .await
            .unwrap(),
    );
    for _ in 0..2 {
        let mark = clock.wall_deadline(next_mark_after(clock.now()));
        advance_quietly(&clock, &mut [&mut running.driver_waits], mark).await;
    }
    let custody = running.front.custody().unwrap();
    let control = custody
        .request_status(caller.clone(), status_query(request(0xd172)))
        .await;
    let never_sent = custody
        .request_status(caller, status_query(request(0xd173)))
        .await;

    // Assert
    assert!(
        matches!(
            answered_while_up,
            Submission::Answered(ReplyPayload::Mail(CentralMailResult::Done(
                CentralMailAnswer::NoticeCadenceSet { .. }
            )))
        ),
        "{answered_while_up:?}"
    );
    assert!(
        matches!(
            refused,
            Submission::Refused(SubmitRefusal::CentralUnavailable)
        ),
        "{refused:?}"
    );
    assert_eq!(asked_at, answered_at, "refused at once, without waiting");
    assert!(
        matches!(control, CustodyRequestStatus::Answered(_)),
        "Central keeps the command it answered: {control:?}"
    );
    assert_eq!(
        never_sent,
        CustodyRequestStatus::NotFound,
        "Central never received the refused command"
    );
    assert_eq!(running.system.close().await, CloseReport::Closed);
    central.close().await.unwrap();
}
