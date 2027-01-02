//! Inspect, follow and request status share one writer and command owner.
use crate::bounded_prompt_pages::NoApprovals;
use crate::r67_r66_bodies_and_bytes::{stage, two_kib_body};
use crate::support::{
    authority_feed::{snapshot, sync},
    command_rig::{
        MACHINE, RUN, Rig, TestSession, driver, interrupt, person, queue, reader, turn, workspace,
    },
    made_up_agent::Placement,
};
use sqlx::{Connection, SqliteConnection};
use std::{num::NonZeroU32, sync::Arc};
use switchboard_session_calls::{
    CommandAction, CommandEnding, FollowFrame, FollowRequest, FollowStart, InspectRequest,
    ReadContractVersion as Version, RequestStatusOutcome, RequestStatusRequest,
    RequestStatusResponse, SessionCallResponse, SessionPosition, WaitingPromptState,
};
use switchboard_session_payloads::{
    CommandRefusalCode as Code, SessionEventPayload, WaitingReason as Why,
};
use switchboard_session_ports::{
    FollowFrames, SessionCommandPort, SessionReadPort, test_support::fixture_feed_epoch,
};
use switchboard_session_read_service::{ReadServiceParts, SessionReadService};
use workspace_ids::RequestId;

async fn cause(why: Why) -> (Rig, TestSession, RequestId) {
    let mut rig = Rig::open().await;
    let session = rig.add_session("reasons", Some(&workspace(1))).await;
    let who = driver(person(1), &workspace(1));
    let busy = turn("busy");
    rig.agent.begin_turn(busy.clone());
    let (mut id, answer) = stage(&rig, &who, &session, &two_kib_body(1)).await;
    assert!(matches!(answer, CommandEnding::Queued { .. }));
    match why {
        Why::AccountSwitching => panic!("account switching requires the provider store fixture"),
        Why::TurnRunning => {}
        Why::StopSettling | Why::Stopped | Why::BehindHeld => {
            let request = rig.command(&session, &rig.new_request_id(), interrupt(&busy));
            assert!(matches!(
                rig.ending(&who, request).await,
                CommandEnding::StopRequested { .. }
            ));
            if why != Why::StopSettling {
                rig.end_turn(&session).await;
            }
            if why == Why::BehindHeld {
                id = rig.new_request_id();
                let request = rig.command(&session, &id, queue("another"));
                assert!(matches!(
                    rig.ending(&who, request).await,
                    CommandEnding::Queued { .. }
                ));
            }
        }
        Why::SessionClosed => {
            let request = rig.command(&session, &rig.new_request_id(), CommandAction::CloseSession);
            assert!(matches!(
                rig.ending(&who, request).await,
                CommandEnding::Closed { .. }
            ));
        }
        Why::Restarted => rig = Box::pin(rig.restart()).await,
        Why::AgentGone => {
            rig.agent.set_loaded(false);
            rig.end_turn(&session).await;
        }
        Why::CentralUnavailable => {
            rig.gate.authority_lost();
            rig.end_turn(&session).await;
            sync(&rig.feed, snapshot(fixture_feed_epoch()));
        }
        Why::ConfirmNeeded | Why::SenderMayNotDrive => {
            rig.gate
                .record_person(&person(1), 2, Some(why == Why::ConfirmNeeded));
            rig.end_turn(&session).await;
            // A withdrawn sender cannot read a reason through the expired grant.
            assert_eq!(
                rig.status(&who, &session, &id).await,
                RequestStatusResponse::Refused
            );
            rig = Box::pin(rig.restart()).await;
        }
        Why::RecordingBehind => {
            rig.agent.refuse_new_work(Code::RecordingBehind);
            rig.end_turn(&session).await;
        }
        Why::TextUnreadable | Why::TextDamaged => {
            let mut db = SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
                .await
                .expect("open fixture");
            if why == Why::TextDamaged {
                sqlx::query("UPDATE session_body_blobs SET body=zeroblob(full_bytes)")
                    .execute(&mut db)
                    .await
                    .expect("damage referenced text");
            } else {
                sqlx::query(
                    "ALTER TABLE session_body_blobs RENAME COLUMN full_bytes TO missing_size",
                )
                .execute(&mut db)
                .await
                .expect("interrupt body reads");
            }
            db.close().await.expect("close fixture");
            rig.end_turn(&session).await;
        }
        Why::ContentUnsupported | Why::MayHaveBeenSent => {
            rig.agent.answer_next([if why == Why::ContentUnsupported {
                Placement::Refuse(Code::ContentUnsupported)
            } else {
                Placement::Lost
            }]);
            rig.end_turn(&session).await;
        }
    }
    (rig, session, id)
}

async fn check_reason(why: Why) {
    let (rig, session, id) = Box::pin(cause(why)).await;
    let who = driver(person(1), &workspace(1));
    let limited = reader(person(2), &workspace(1));
    let connection = read_connection(&rig);
    let head = rig
        .writer
        .head(&session.key)
        .await
        .expect("read head")
        .expect("saved history");
    let saved = !matches!(
        why,
        Why::TurnRunning
            | Why::StopSettling
            | Why::RecordingBehind
            | Why::TextUnreadable
            | Why::CentralUnavailable
    );
    assert_eq!(rig.waiting(&session).await, rig.rebuilt(&session).await);
    let entry = rig
        .waiting(&session)
        .await
        .into_iter()
        .find(|e| e.request_id == id)
        .expect("queued prompt");
    assert_eq!(entry.hold_reason, saved.then_some(why), "{why:?}");
    for (principal, version, detail) in [
        (&who, Version::V2, true),
        (&who, Version::V1, false),
        (&limited, Version::V2, false),
    ] {
        let response = connection
            .inspect(
                principal,
                InspectRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    read_version: version,
                },
            )
            .await;
        let SessionCallResponse::Ok {
            waiting_prompts, ..
        } = response
        else {
            panic!("{why:?}: {response:?}")
        };
        let shown = waiting_prompts.iter().find(|entry| entry.request_id == id);
        if !detail && why == Why::MayHaveBeenSent {
            assert!(shown.is_none());
        } else {
            let shown = shown.expect("listed");
            assert_eq!(shown.reason, detail.then_some(why), "{why:?}");
            let expected = match why {
                Why::MayHaveBeenSent => WaitingPromptState::MayHaveBeenSent,
                Why::ContentUnsupported | Why::SenderMayNotDrive | Why::TextDamaged if detail => {
                    WaitingPromptState::CannotBeSent
                }
                Why::TurnRunning
                | Why::StopSettling
                | Why::RecordingBehind
                | Why::TextUnreadable
                | Why::CentralUnavailable => WaitingPromptState::Queued,
                _ => WaitingPromptState::Paused,
            };
            assert_eq!(shown.state, expected, "{why:?}");
        }
        let reply = rig
            .service
            .query_request_status(
                principal,
                RequestStatusRequest {
                    address: session.address.clone(),
                    request_id: id.clone(),
                    read_version: version,
                },
            )
            .await;
        if !detail && version == Version::V2 {
            assert_eq!(reply, RequestStatusResponse::Refused);
            continue;
        }
        assert!(
            matches!(reply,RequestStatusResponse::Answered {outcome:RequestStatusOutcome::OnRecord{waiting_reason,..},..} if waiting_reason==detail.then_some(why)),
            "{why:?} {reply:?}"
        );
        if !saved {
            continue;
        }
        let mut stream = connection
            .follow(
                principal,
                FollowRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    read_version: version,
                    max_bytes: NonZeroU32::new(1 << 20).expect("positive byte limit"),
                    start: FollowStart::AfterPosition {
                        position: SessionPosition::SavedHistory {
                            history_id: head.history_id.as_str().parse().expect("history id"),
                            event: 0.into(),
                        },
                    },
                },
            )
            .await;
        let mut seen = false;
        for _ in 0..head.newest_event_number {
            let Some(FollowFrame::Event {
                record,
                position: SessionPosition::SavedHistory { event, .. },
                ..
            }) = stream.next_frame().await
            else {
                panic!("expected receipt for {why:?}")
            };
            if let SessionEventPayload::ReceiptStatus { status } = record.payload {
                if !detail {
                    assert_eq!(status.waiting_reason, None);
                }
                seen |= status.waiting_reason == Some(why);
            }
            if event.get() == head.newest_event_number {
                break;
            }
        }
        assert_eq!(seen, detail, "{why:?}");
    }
}

#[tokio::test]
async fn each_wait_is_visible_only_at_the_admitted_version_and_rights() {
    for why in [
        Why::TurnRunning,
        Why::StopSettling,
        Why::Stopped,
        Why::BehindHeld,
        Why::SessionClosed,
        Why::Restarted,
        Why::AgentGone,
        Why::CentralUnavailable,
        Why::ConfirmNeeded,
        Why::SenderMayNotDrive,
        Why::RecordingBehind,
        Why::TextUnreadable,
        Why::TextDamaged,
        Why::ContentUnsupported,
        Why::MayHaveBeenSent,
    ] {
        Box::pin(check_reason(why)).await;
    }
}

fn read_connection(rig: &Rig) -> switchboard_session_read_service::ReadConnection {
    SessionReadService::with_waiting_reasons(
        ReadServiceParts {
            writer: rig.writer.clone(),
            directory: rig.directory.clone(),
            disclosure: Arc::new(NoApprovals),
            gate: rig.gate.clone(),
            clock: rig.clock.clone(),
            machine_id: MACHINE.parse().expect("machine id"),
            router_run_id: RUN.parse().expect("run id"),
            limits: Default::default(),
        },
        Some(Arc::new(rig.service.clone())),
    )
    .connect()
}

#[tokio::test]
async fn every_passing_reason_invalidates_an_open_driver_view() {
    use central_link_protocol::ticket_authority_feed::AuthorityFloor;
    for why in [
        Why::TurnRunning,
        Why::StopSettling,
        Why::RecordingBehind,
        Why::CentralUnavailable,
        Why::TextUnreadable,
    ] {
        let rig = Rig::open().await;
        let space = workspace(1);
        let session = rig.add_session("signal", Some(&space)).await;
        let sender = driver(person(1), &space);
        let busy = turn("running");
        rig.agent.begin_turn(busy.clone());
        if why != Why::TurnRunning {
            let (_, answer) = stage(&rig, &sender, &session, &two_kib_body(3)).await;
            assert!(matches!(answer, CommandEnding::Queued { .. }));
        }
        if why == Why::CentralUnavailable {
            // Keep the observing driver admitted while the queued sender lacks a floor.
            let mut partial = snapshot(fixture_feed_epoch());
            partial.floors.retain(|floor|!matches!(floor,AuthorityFloor::Person{person_id,..} if *person_id==person(1)));
            sync(&rig.feed, partial);
        }
        let observer = driver(person(2), &space);
        let connection = read_connection(&rig);
        let mut stream = connection
            .follow(
                &observer,
                FollowRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    read_version: Version::V2,
                    max_bytes: NonZeroU32::new(1 << 20).expect("limit"),
                    start: FollowStart::BaselineAsOf { as_of: None },
                },
            )
            .await;
        assert!(matches!(
            stream.next_frame().await,
            Some(FollowFrame::Baseline { .. })
        ));
        match why {
            Why::TurnRunning => {
                let request = rig.command(&session, &rig.new_request_id(), queue("queued"));
                assert!(matches!(
                    rig.ending(&sender, request).await,
                    CommandEnding::Queued { .. }
                ));
            }
            Why::StopSettling => {
                let request = rig.command(&session, &rig.new_request_id(), interrupt(&busy));
                assert!(matches!(
                    rig.ending(&sender, request).await,
                    CommandEnding::StopRequested { .. }
                ));
            }
            Why::TextUnreadable => {
                let mut db = SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
                    .await
                    .expect("fixture");
                sqlx::query(
                    "ALTER TABLE session_body_blobs RENAME COLUMN full_bytes TO missing_size",
                )
                .execute(&mut db)
                .await
                .expect("fault");
                db.close().await.expect("close");
                rig.end_turn(&session).await;
            }
            Why::RecordingBehind => {
                rig.agent.refuse_new_work(Code::RecordingBehind);
                rig.end_turn(&session).await;
            }
            Why::CentralUnavailable => {
                rig.end_turn(&session).await;
            }
            other => panic!("expected a passing reason {other:?}"),
        }
        let signal = async {
            loop {
                match stream.next_frame().await {
                    Some(frame @ FollowFrame::WaitingListChanged { .. }) => return frame,
                    Some(FollowFrame::Event { record, .. }) => {
                        if let SessionEventPayload::ReceiptStatus { status } = record.payload {
                            assert_eq!(status.waiting_reason, None);
                        }
                    }
                    other => panic!("lost signal {why:?}: {other:?}"),
                }
            }
        };
        let frame = tokio::select! {
            hint=signal=>hint,
            ()=async {for _ in 0..100_000 {tokio::task::yield_now().await;}}=>panic!("no signal for {why:?}"),
        };
        let hint = serde_json::to_value(frame).expect("encode");
        assert_eq!(hint.as_object().expect("frame").len(), 2);
        assert_eq!(hint["kind"], "waitingListChanged");
        assert!(hint["ordinal"].as_u64().is_some());
        let response = connection
            .inspect(
                &observer,
                InspectRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    read_version: Version::V2,
                },
            )
            .await;
        assert!(
            matches!(response,SessionCallResponse::Ok{waiting_prompts,..} if matches!(&waiting_prompts[..],[entry] if entry.reason==Some(why) && entry.state==WaitingPromptState::Queued)),
            "{why:?}"
        );
    }
}
