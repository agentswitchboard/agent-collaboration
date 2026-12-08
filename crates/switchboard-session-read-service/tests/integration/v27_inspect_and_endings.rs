//! V27: every read call's endings over a real session log. Inspect never starts or loads a
//! session; every refusal is the same bytes whatever its reason; a moved attachment, a closed
//! repair gate and a stalled reply each end the way the contract names; every answer carries
//! the full read address and an empty prompt list.

use std::sync::Arc;
use std::time::Duration;

use switchboard_session_calls::{
    AuthorizedSessionEnding, FollowEnd, FollowFrame, FollowRequest, FollowStart, InspectRequest,
    InspectResponse, MachineReadEnding, PageRequest, PageSelector, ReadContractVersion,
    SearchRequest, SearchResponse, SearchSelector, SessionCallResponse, SessionReadEnding,
    SessionReadiness, StartAgainReason, UnavailableReason, WaitingApprovalsRequest,
};
use switchboard_session_ports::{FollowFrames, SessionReadPort, VerifiedReadPrincipal};
use switchboard_session_read_service::{FollowAttemptOutcome, FollowReader, ReadAttempts};
use workspace_ids::SessionReadAddress;

use crate::support::{
    Rig, TestSession, body_of, drain, finished, limit, newest_page, owner, person, ticket_reader,
    workspace,
};

fn inspect_request(address: &SessionReadAddress) -> InspectRequest {
    InspectRequest {
        address: address.clone(),
        read_version: ReadContractVersion::FIRST,
    }
}

fn unserved_version() -> ReadContractVersion {
    ReadContractVersion::try_from(2_u64).expect("version")
}

#[tokio::test]
async fn inspect_reports_live_and_saved_sessions_with_their_head_and_starts_nothing() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let live = rig.add_session("live", Some(&a), true).await;
    let saved = rig.add_session("saved", Some(&a), false).await;
    rig.save(&live, finished("one", 1, "hello")).await;
    let head = rig.save(&live, finished("two", 2, "again")).await;
    let connection = rig.connect();

    let live_reply = connection
        .inspect(&reader, inspect_request(&live.address))
        .await;
    let saved_reply = connection
        .inspect(&reader, inspect_request(&saved.address))
        .await;

    let SessionCallResponse::Ok {
        address,
        waiting_prompts,
        body,
    } = live_reply
    else {
        panic!("live inspect answered: {live_reply:?}");
    };
    assert_eq!(address, live.address, "the full read address comes back");
    assert!(waiting_prompts.is_empty());
    assert!(matches!(
        body.readiness,
        SessionReadiness::Live { saved_head, router_run_id, .. }
            if saved_head.get() == head && router_run_id == rig.run_id()
    ));
    assert!(matches!(
        body_of(saved_reply).readiness,
        SessionReadiness::SavedNotLoaded { saved_head, .. } if saved_head.get() == 0
    ));
    let entry = switchboard_session_read_service::ReadSessionDirectory::locate(
        rig.directory.as_ref(),
        &saved.address.session_id,
    )
    .expect("listed");
    assert!(!entry.running, "reading a saved session never starts it");
}

/// Every call a refused caller can make, serialized.
async fn refusals(
    rig: &Rig,
    principal: &VerifiedReadPrincipal,
    address: &SessionReadAddress,
    version: ReadContractVersion,
) -> Vec<String> {
    let connection = rig.connect();
    let inspect: InspectResponse = connection
        .inspect(
            principal,
            InspectRequest {
                address: address.clone(),
                read_version: version,
            },
        )
        .await;
    let page = connection
        .page(
            principal,
            PageRequest {
                address: address.clone(),
                selector: PageSelector::Newest,
                limit: limit(10),
                max_bytes: limit(1 << 20),
                read_version: version,
            },
        )
        .await;
    let waits = connection
        .waiting_approvals(
            principal,
            WaitingApprovalsRequest {
                address: address.clone(),
                pin_id: "01a22cde-9655-7901-9dfd-3bd58f3b9999".parse().expect("pin"),
                read_version: version,
            },
        )
        .await;
    let mut follow = connection
        .follow(
            principal,
            FollowRequest {
                address: address.clone(),
                start: FollowStart::BaselineAsOf { as_of: None },
                max_bytes: limit(1 << 20),
                read_version: version,
            },
        )
        .await;
    let follow_frames = drain(&mut follow).await;
    vec![
        serde_json::to_string(&inspect).expect("encode"),
        serde_json::to_string(&page).expect("encode"),
        serde_json::to_string(&waits).expect("encode"),
        serde_json::to_string(&follow_frames).expect("encode"),
    ]
}

#[tokio::test]
async fn a_nonexistent_an_unauthorized_a_local_only_and_a_malformed_read_are_refused_alike() {
    let rig = Rig::open().await;
    let (a, b) = (workspace(1), workspace(2));
    let in_b = rig.add_session("in-b", Some(&b), true).await;
    let local = rig.add_session("local", None, true).await;
    rig.save(&in_b, finished("one", 1, "secret")).await;
    rig.save(&local, finished("one", 1, "private")).await;
    let reader_of_a = ticket_reader(person(2), &[&a]);
    let reader_of_b = ticket_reader(person(2), &[&b]);
    let mut nowhere = in_b.address.clone();
    nowhere.session_id = "never-made".parse().expect("session id");
    let mut other_machine = in_b.address.clone();
    other_machine.machine_id = "01a22cde-9655-7901-9dfd-3bd58f3bffff"
        .parse()
        .expect("machine");

    let baseline = refusals(&rig, &reader_of_a, &nowhere, ReadContractVersion::FIRST).await;
    let cases = [
        (
            "unauthorized workspace",
            refusals(
                &rig,
                &reader_of_a,
                &in_b.address,
                ReadContractVersion::FIRST,
            )
            .await,
        ),
        (
            "remote ticket on a local-only session",
            refusals(
                &rig,
                &reader_of_b,
                &local.address,
                ReadContractVersion::FIRST,
            )
            .await,
        ),
        (
            "loopback on another workspace's session",
            refusals(&rig, &owner(), &in_b.address, ReadContractVersion::FIRST).await,
        ),
        (
            "unserved contract version",
            refusals(&rig, &reader_of_b, &in_b.address, unserved_version()).await,
        ),
        (
            "another machine's address",
            refusals(
                &rig,
                &reader_of_b,
                &other_machine,
                ReadContractVersion::FIRST,
            )
            .await,
        ),
    ];

    assert_eq!(
        baseline[0],
        r#"{"kind":"ending","ending":{"kind":"refused"}}"#
    );
    assert!(
        baseline[3].contains(r#""end":{"kind":"refused"}"#),
        "{}",
        baseline[3]
    );
    for (reason, seen) in cases {
        assert_eq!(
            seen, baseline,
            "{reason} must read exactly like a session that does not exist"
        );
    }

    let search = |principal: VerifiedReadPrincipal, version, machine| {
        let connection = rig.connect();
        async move {
            serde_json::to_string(
                &connection
                    .search(
                        &principal,
                        SearchRequest {
                            machine_id: machine,
                            selector: SearchSelector::Next {
                                result_id: "01a22cde-9655-7901-9dfd-3bd58f3b9998"
                                    .parse()
                                    .expect("result"),
                                from_hit: 0,
                            },
                            limit: limit(10),
                            read_version: version,
                        },
                    )
                    .await,
            )
            .expect("encode")
        }
    };
    let unknown = search(
        reader_of_b.clone(),
        ReadContractVersion::FIRST,
        rig.machine_id(),
    )
    .await;
    assert_eq!(
        search(reader_of_b.clone(), unserved_version(), rig.machine_id()).await,
        unknown
    );
    assert_eq!(
        search(
            reader_of_b,
            ReadContractVersion::FIRST,
            other_machine.machine_id
        )
        .await,
        unknown
    );
}

#[tokio::test]
async fn a_moved_attachment_starts_again_with_the_full_address() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("moved", Some(&a), true).await;
    rig.directory.move_attachment(&session.address.session_id);

    let reply = rig
        .connect()
        .inspect(&reader, inspect_request(&session.address))
        .await;
    assert_eq!(
        reply,
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::StartAgain {
                    address: session.address.clone(),
                    reason: StartAgainReason::AttachmentChanged,
                },
            },
        }
    );
}

#[tokio::test]
async fn reads_end_unavailable_until_restart_repair_has_run() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("repairing", Some(&a), true).await;
    rig.save(&session, finished("one", 1, "hello")).await;
    let rig = rig.restart(false).await;
    let connection = rig.connect();

    assert_eq!(
        connection
            .inspect(&reader, inspect_request(&session.address))
            .await,
        SessionCallResponse::PreTargetEnding {
            ending: MachineReadEnding::Unavailable {
                machine_id: rig.machine_id(),
                reason: UnavailableReason::Recovering,
            },
        }
    );
    let search = connection
        .search(
            &reader,
            SearchRequest {
                machine_id: rig.machine_id(),
                selector: SearchSelector::Words {
                    words: "hello".parse().expect("words"),
                },
                limit: limit(10),
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await;
    assert_eq!(
        search,
        SearchResponse::Ending {
            ending: MachineReadEnding::Unavailable {
                machine_id: rig.machine_id(),
                reason: UnavailableReason::Recovering,
            },
        }
    );
    let mut follow = connection
        .follow(
            &reader,
            FollowRequest {
                address: session.address.clone(),
                start: FollowStart::BaselineAsOf { as_of: None },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await;
    assert!(matches!(
        drain(&mut follow).await.as_slice(),
        [FollowFrame::End {
            end: FollowEnd::Ended {
                ending: AuthorizedSessionEnding::Unavailable {
                    reason: UnavailableReason::Recovering,
                    ..
                },
                last_position: None,
            },
            ..
        }]
    ));

    rig.writer.run_startup_recovery().await.expect("repair");
    assert!(matches!(
        connection
            .inspect(&reader, inspect_request(&session.address))
            .await,
        SessionCallResponse::Ok { .. }
    ));
}

#[tokio::test]
async fn a_reply_held_past_the_call_deadline_ends_cancelled_or_timed_out() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("stalled", Some(&a), true).await;
    let held = rig.gate.release_hold().hold().await;
    let connection = Arc::new(rig.connect());
    let call = {
        let connection = Arc::clone(&connection);
        let address = session.address.clone();
        tokio::spawn(async move { connection.inspect(&reader, inspect_request(&address)).await })
    };
    rig.gate.release_hold().until_waiting(1).await;
    rig.clock.advance(Duration::from_secs(11)).expect("advance");

    assert_eq!(
        call.await.expect("call"),
        SessionCallResponse::Ending {
            ending: SessionReadEnding::Authorized {
                ending: AuthorizedSessionEnding::CancelledOrTimedOut {
                    address: session.address.clone(),
                },
            },
        }
    );
    drop(held);
}

#[tokio::test]
async fn all_five_calls_answer_a_saved_session_that_no_agent_runs() {
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session = rig.add_session("saved", Some(&a), false).await;
    rig.save(&session, finished("one", 1, "kingfisher")).await;
    let connection = rig.connect();

    let inspect = connection
        .inspect(&reader, inspect_request(&session.address))
        .await;
    let page = body_of(newest_page(&connection, &reader, &session, 5).await);
    let waits = connection
        .waiting_approvals(
            &reader,
            WaitingApprovalsRequest {
                address: session.address.clone(),
                pin_id: page.pin_id.clone(),
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await;
    let search = connection
        .search(
            &reader,
            SearchRequest {
                machine_id: rig.machine_id(),
                selector: SearchSelector::Words {
                    words: "kingfisher".parse().expect("words"),
                },
                limit: limit(10),
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await;
    let mut follow = connection
        .follow(
            &reader,
            FollowRequest {
                address: session.address.clone(),
                start: FollowStart::AfterPage {
                    history_id: page.history_id.clone(),
                    as_of: page.as_of,
                },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await;
    rig.save(&session, finished("two", 2, "heron")).await;
    let first = follow.next_frame().await.expect("frame");

    assert!(matches!(inspect, SessionCallResponse::Ok { .. }));
    assert_eq!(page.items.len(), 1);
    assert!(matches!(waits, SessionCallResponse::Ok { .. }));
    assert!(matches!(search, SearchResponse::Ok { body } if body.hits.len() == 1));
    assert!(matches!(first, FollowFrame::Event { position, .. }
        if matches!(position, switchboard_session_calls::SessionPosition::SavedHistory { event, .. } if event.get() == 2)));
}

/// A follow attempt dropped before its end frame keeps only what the reader applied; a
/// superseded attempt's late reply is ignored.
#[tokio::test]
async fn a_dropped_attempt_resumes_from_what_was_applied_and_a_late_reply_is_ignored() {
    struct Scripted(std::collections::VecDeque<FollowFrame>);
    impl FollowFrames for Scripted {
        fn next_frame(&mut self) -> impl Future<Output = Option<FollowFrame>> + Send {
            std::future::ready(self.0.pop_front())
        }
    }
    let rig = Rig::open().await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let session: TestSession = rig.add_session("attempts", Some(&a), true).await;
    for index in 1..=3 {
        rig.save(&session, finished(&format!("i{index}"), index, "text"))
            .await;
    }
    let connection = rig.connect();
    let mut live = connection
        .follow(
            &reader,
            FollowRequest {
                address: session.address.clone(),
                start: FollowStart::AfterPage {
                    history_id: body_of(newest_page(&connection, &reader, &session, 1).await)
                        .history_id,
                    as_of: 0_u64.into(),
                },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await;
    let offered: Vec<FollowFrame> = vec![
        live.next_frame().await.expect("1"),
        live.next_frame().await.expect("2"),
        live.next_frame().await.expect("3"),
    ];
    // The link drops after three offered frames; the reader applied only the first two.
    let mut reader_state = FollowReader::default();
    let mut applied = 0;
    let outcome = reader_state
        .run(&mut Scripted(offered.into_iter().collect()), |_| {
            applied += 1;
            applied <= 2
        })
        .await;
    assert_eq!(outcome, FollowAttemptOutcome::Dropped);
    let FollowStart::AfterPosition { position } = reader_state.resume_start() else {
        panic!("resumes after a position");
    };
    let mut resumed = connection
        .follow(
            &reader,
            FollowRequest {
                address: session.address.clone(),
                start: FollowStart::AfterPosition { position },
                max_bytes: limit(1 << 20),
                read_version: ReadContractVersion::FIRST,
            },
        )
        .await;
    assert!(
        matches!(
            resumed.next_frame().await,
            Some(FollowFrame::Event { position: switchboard_session_calls::SessionPosition::SavedHistory { event, .. }, .. })
                if event.get() == 3
        ),
        "the event offered but not applied is sent again"
    );

    let mut attempts = ReadAttempts::default();
    let first = attempts.begin();
    let second = attempts.begin();
    assert_eq!(attempts.accept(first, "late reply"), None);
    assert_eq!(
        attempts.accept(second, "current reply"),
        Some("current reply")
    );
}
