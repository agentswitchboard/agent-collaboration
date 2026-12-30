//! V26, reader half (R56): the waits a session's log had open at a pinned event, never the
//! list of what is pending; who the approval was for is shown only to its destinations; the
//! authority's list is kept apart and is never read as empty.

use switchboard_session_calls::{
    AuthorityWaitingList, ObservedWaitRequest, ReadContractVersion, SessionCallResponse,
    SessionReadEnding, WaitingApprovalsRequest, WaitingApprovalsResponse,
};
use switchboard_session_events::ApprovalWaitRecord;
use switchboard_session_log::SessionLogSessionInput;
use switchboard_session_ports::{SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::ReadConnection;
use workspace_ids::{ApprovalRequestId, PinId};

use crate::support::{
    Rig, TestSession, body_of, finished, newest_page, person, ticket_reader, workspace,
};

async fn waits(
    connection: &ReadConnection,
    principal: &VerifiedReadPrincipal,
    session: &TestSession,
    pin_id: PinId,
) -> WaitingApprovalsResponse {
    connection
        .waiting_approvals(
            principal,
            WaitingApprovalsRequest {
                side_lease_id: None,
                address: session.address.clone(),
                pin_id,
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await
}

fn wait(private_ref: &str) -> ApprovalWaitRecord {
    ApprovalWaitRecord {
        private_ref: private_ref.to_owned(),
        turn_id: Some("turn-1".parse().expect("turn")),
        item_id: None,
    }
}

#[tokio::test]
async fn a_wait_open_at_n_reads_open_at_n_after_it_closes_and_only_destinations_see_which() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let session = rig.add_session("waits", Some(&a), true).await;
    let destination = ticket_reader(person(2), &[&a]);
    let bystander = ticket_reader(person(3), &[&a]);
    let request: ApprovalRequestId = "01a22cde-9655-7901-9dfd-3bd58f3b3001"
        .parse()
        .expect("request");
    rig.disclosure
        .allow(person(2), "wait-ref-1", request.clone());
    rig.save(&session, finished("one", 1, "before the wait"))
        .await;
    let input = SessionLogSessionInput {
        session_key: session.key.clone(),
        agent_kind: None,
        agent_session_id: None,
    };
    rig.writer
        .force_wait_open(input, wait("wait-ref-1"), crate::support::RUN.to_owned())
        .await
        .expect("wait opened");
    let destination_connection = rig.connect();
    let bystander_connection = rig.connect();
    let pinned_open =
        body_of(newest_page(&destination_connection, &destination, &session, 5).await);
    let bystander_pin = body_of(newest_page(&bystander_connection, &bystander, &session, 5).await);

    rig.writer
        .record_wait_closed(wait("wait-ref-1"))
        .await
        .expect("wait closed");

    let at_open = body_of(
        waits(
            &destination_connection,
            &destination,
            &session,
            pinned_open.pin_id.clone(),
        )
        .await,
    );
    assert_eq!(at_open.as_of, pinned_open.as_of);
    assert_eq!(
        at_open.observed.len(),
        1,
        "a wait closed after N still reads open at N"
    );
    assert_eq!(at_open.observed[0].opened_at.get(), 2);
    assert_eq!(
        at_open.observed[0].request,
        ObservedWaitRequest::Visible {
            approval_request_id: request
        }
    );
    assert_eq!(
        at_open.authority,
        AuthorityWaitingList::Unavailable,
        "the authority's list is never made from the log"
    );

    let redacted = body_of(
        waits(
            &bystander_connection,
            &bystander,
            &session,
            bystander_pin.pin_id,
        )
        .await,
    );
    assert_eq!(redacted.observed[0].request, ObservedWaitRequest::Redacted);
    assert!(
        !serde_json::to_string(&redacted)
            .expect("encode")
            .contains("wait-ref-1"),
        "the Router's private reference is never shown"
    );

    let after_close =
        body_of(newest_page(&destination_connection, &destination, &session, 5).await);
    let later = body_of(
        waits(
            &destination_connection,
            &destination,
            &session,
            after_close.pin_id,
        )
        .await,
    );
    assert!(
        later.observed.is_empty(),
        "a pin after the close sees no open wait: the log is not a pending list"
    );
    assert_eq!(later.authority, AuthorityWaitingList::Unavailable);
}

#[tokio::test]
async fn waits_of_a_workspace_the_caller_cannot_read_are_refused_like_anything_else() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let session = rig.add_session("waits", Some(&a), true).await;
    rig.save(&session, finished("one", 1, "text")).await;
    let reader = ticket_reader(person(2), &[&a]);
    let outsider = ticket_reader(person(2), &[&b]);
    let connection = rig.connect();
    let pin = body_of(newest_page(&connection, &reader, &session, 5).await).pin_id;

    assert_eq!(
        waits(&connection, &outsider, &session, pin.clone()).await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Refused
        }
    );
    assert_eq!(
        waits(&rig.connect(), &reader, &session, pin).await,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: switchboard_session_calls::AuthorizedSessionEnding::StartAgain {
                    address: session.address.clone(),
                    reason: switchboard_session_calls::StartAgainReason::PinExpired,
                },
            },
        },
        "a pin is honoured only on the connection that took it; an authorized reader on \
         another connection starts again"
    );
}

#[tokio::test]
async fn a_wait_without_a_turn_sends_only_the_hint_to_a_bystander() {
    use crate::v22_pages_against_live_writer::{follow_from, next_frame_without_time};
    use switchboard_session_calls::{FollowFrame, FollowStart, SessionPosition};
    let rig = Rig::open().await;
    let w = workspace(1);
    let session = rig.add_session("unbound-wait", Some(&w), true).await;
    let reader = ticket_reader(person(2), &[&w]);
    let connection = rig.connect();
    let page = body_of(newest_page(&connection, &reader, &session, 1).await);
    let mut stream = follow_from(
        &connection,
        &reader,
        &session,
        FollowStart::AfterPage {
            history_id: page.history_id,
            as_of: page.as_of,
        },
        1 << 20,
    )
    .await;
    let wait = || ApprovalWaitRecord {
        private_ref: "private".into(),
        turn_id: None,
        item_id: None,
    };
    rig.writer
        .force_wait_open(
            SessionLogSessionInput {
                session_key: session.key.clone(),
                agent_kind: None,
                agent_session_id: None,
            },
            wait(),
            crate::support::RUN.into(),
        )
        .await
        .expect("open");
    rig.writer.record_wait_closed(wait()).await.expect("close");
    for n in 1..=2 {
        let FollowFrame::Event {
            position: SessionPosition::SavedHistory { event, .. },
            record,
            ..
        } = next_frame_without_time(&mut stream).await
        else {
            panic!("missing wait hint")
        };
        assert_eq!(event.get(), n);
        assert_eq!(
            serde_json::to_value(record).expect("record"),
            serde_json::json!({
                "formatVersion":1,"encoding":"plainJson","requestId":"","payload":{"kind":"approvalsChanged"}
            })
        );
    }
}

#[tokio::test]
async fn two_waits_after_a_thousand_events_stay_in_open_order() {
    let rig = Rig::open().await;
    let space = workspace(1);
    let session = rig.add_session("long-history", Some(&space), true).await;
    let reader = ticket_reader(person(2), &[&space]);
    for batch in 0..10 {
        let events = (1..=100)
            .map(|n| {
                let place = batch * 100 + n;
                rig.writer
                    .new_event(finished(&format!("item-{place}"), place, "before"))
            })
            .collect();
        rig.writer
            .commit_events(session.key.clone(), None, events)
            .await
            .unwrap();
    }
    for id in ["z", "a"] {
        rig.writer
            .force_wait_open(
                SessionLogSessionInput {
                    session_key: session.key.clone(),
                    agent_kind: None,
                    agent_session_id: None,
                },
                wait(id),
                crate::support::RUN.to_owned(),
            )
            .await
            .unwrap();
    }
    let connection = rig.connect();
    let pin = body_of(newest_page(&connection, &reader, &session, 5).await);
    rig.writer.record_wait_closed(wait("z")).await.unwrap();
    let body = body_of(waits(&connection, &reader, &session, pin.pin_id).await);
    assert_eq!(
        body.observed
            .iter()
            .map(|w| w.opened_at.get())
            .collect::<Vec<_>>(),
        [1001, 1002]
    );
    assert!(
        body.observed
            .iter()
            .all(|w| w.request == ObservedWaitRequest::Redacted)
    );
    assert_eq!(body.authority, AuthorityWaitingList::Unavailable);
}
