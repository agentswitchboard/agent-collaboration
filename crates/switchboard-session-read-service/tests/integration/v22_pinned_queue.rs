//! R52, R66 and R72. A pin keeps its queue, but every read still needs authority.
use std::time::Duration;

use switchboard_session_calls::{
    AuthorizedSessionEnding, HitMatch, InspectRequest, PageBody, PageRequest, PageResponse,
    PageSelector, ReadContractVersion, SearchHitRef, SessionCallResponse, SessionReadEnding,
    SessionReadiness, StartAgainReason, WaitingApprovalsRequest, WaitingApprovalsResponse,
    WaitingPromptState, WaitingPromptSummary,
};
use switchboard_session_log::{
    CommandEvent, QueuePauseReason, SessionLogEventPayload, WaitingState,
};
use switchboard_session_payloads::BoundedText;
use switchboard_session_ports::{
    SessionReadPort, VerifiedReadPrincipal, test_support::fixture_ticket_binding,
};
use switchboard_session_read_service::ReadConnection;

use crate::support::{
    Rig, TestSession, bound_ticket_reader, finished, limit, newest_page, person, reply,
    ticket_reader, workspace,
};
use crate::v22_revocation::Advance;
use crate::v29_receipts_to_readers::{QUEUED, queued_prompt, queued_prompt_at};

const SECOND: &str = "019f0000-0000-7000-8000-000000000102";
const SECOND_TEXT: &str = "private follow-up task";
const SECOND_ALIAS: &str = "private queue label";

pub(crate) fn first_entry(version: u32, state: WaitingPromptState) -> WaitingPromptSummary {
    WaitingPromptSummary {
        reason: None,
        request_id: QUEUED.parse().expect("first request"),
        version: limit(version),
        order: limit(1),
        state,
        preview: BoundedText::whole("run the tests next"),
        display_alias: Some("row-3".into()),
    }
}

fn second_entry(version: u32, state: WaitingPromptState) -> WaitingPromptSummary {
    WaitingPromptSummary {
        reason: None,
        request_id: SECOND.parse().expect("second request"),
        version: limit(version),
        order: limit(2),
        state,
        preview: BoundedText::whole(SECOND_TEXT),
        display_alias: Some(SECOND_ALIAS.into()),
    }
}

fn original_queue() -> [WaitingPromptSummary; 2] {
    [
        first_entry(1, WaitingPromptState::Queued),
        second_entry(1, WaitingPromptState::Queued),
    ]
}

async fn session_with_queue(rig: &Rig) -> TestSession {
    let session = rig.add_session("queue", Some(&workspace(1)), true).await;
    rig.save(&session, finished("one", 1, "before")).await;
    rig.save(&session, finished("two", 2, "at hit")).await;
    rig.save(&session, finished("three", 3, "after")).await;
    rig.save_command(&session, QUEUED, vec![queued_prompt()])
        .await;
    let second = queued_prompt_at(2, SECOND_TEXT, SECOND_ALIAS, WaitingState::Queued);
    assert_eq!(rig.save_command(&session, SECOND, vec![second]).await, 5);
    session
}

async fn claim_first(rig: &Rig, session: &TestSession) {
    let claim = CommandEvent::Claimed {
        admission_id: "admit-first".into(),
        turn_id: None,
    };
    let event = SessionLogEventPayload::Command { command: claim };
    assert_eq!(rig.save_command(session, QUEUED, vec![event]).await, 6);
}

fn page_request(session: &TestSession, selector: PageSelector) -> PageRequest {
    PageRequest {
        side_lease_id: None,
        address: session.address.clone(),
        selector,
        limit: limit(1),
        max_bytes: limit(1 << 20),
        read_version: ReadContractVersion::SERVED,
    }
}

type PinnedReplies = (PageResponse, PageResponse, WaitingApprovalsResponse);

pub(crate) async fn pinned_reads(
    connection: &ReadConnection,
    reader: &VerifiedReadPrincipal,
    session: &TestSession,
    pin: &PageBody,
) -> PinnedReplies {
    let older = PageSelector::OlderThan {
        pin_id: pin.pin_id.clone(),
        before: 2.into(),
    };
    let newer = PageSelector::NewerThan {
        pin_id: pin.pin_id.clone(),
        after: 2.into(),
    };
    let approvals = WaitingApprovalsRequest {
        side_lease_id: None,
        address: session.address.clone(),
        pin_id: pin.pin_id.clone(),
        read_version: ReadContractVersion::SERVED,
    };
    tokio::join!(
        connection.page(reader, page_request(session, older)),
        connection.page(reader, page_request(session, newer)),
        connection.waiting_approvals(reader, approvals),
    )
}

fn with_queue<Body: std::fmt::Debug>(
    response: SessionCallResponse<Body>,
    expected: &[WaitingPromptSummary],
) -> Body {
    let SessionCallResponse::Ok {
        body,
        waiting_prompts,
        ..
    } = response
    else {
        panic!("expected an answer, got {response:?}");
    };
    assert_eq!(waiting_prompts, expected);
    body
}

fn assert_held_queue(
    (older, newer, waits): PinnedReplies,
    pin: &PageBody,
    expected: &[WaitingPromptSummary],
) {
    for (page, item) in [
        (older, reply("one", 1, "before")),
        (newer, reply("three", 3, "after")),
    ] {
        let body = with_queue(page, expected);
        assert_eq!(body.pin_id, pin.pin_id);
        assert_eq!(body.history_id, pin.history_id);
        assert_eq!(body.as_of, pin.as_of);
        assert_eq!(body.items, [item]);
    }
    let body = with_queue(waits, expected);
    assert_eq!(body.pin_id, pin.pin_id);
    assert_eq!(body.history_id, pin.history_id);
    assert_eq!(body.as_of, pin.as_of);
}

fn ended_without_queue(replies: PinnedReplies, expected: SessionReadEnding) {
    let encoded = serde_json::to_string(&replies).expect("wire replies");
    for marker in ["run the tests next", "row-3", SECOND_TEXT, SECOND_ALIAS] {
        assert!(!encoded.contains(marker), "released queue text");
    }
    let (older, newer, waits) = replies;
    for page in [older, newer] {
        assert_eq!(
            page,
            SessionCallResponse::Ending {
                ending: expected.clone()
            }
        );
    }
    assert_eq!(waits, SessionCallResponse::Ending { ending: expected });
}

fn start_again(session: &TestSession) -> SessionReadEnding {
    SessionReadEnding::Authorized {
        ending: AuthorizedSessionEnding::StartAgain {
            address: session.address.clone(),
            reason: StartAgainReason::PinExpired,
        },
    }
}

#[tokio::test]
async fn newest_and_around_keep_their_queue_while_fresh_reads_see_changes() {
    let rig = Rig::open().await;
    let session = session_with_queue(&rig).await;
    let reader = ticket_reader(person(2), &[&workspace(1)]);
    let connection = rig.connect();
    let newest = with_queue(
        newest_page(&connection, &reader, &session, 1).await,
        &original_queue(),
    );
    assert_eq!(newest.as_of.get(), 5);

    // Center on an older hit. The around pin must take its own fresh queue.
    claim_first(&rig, &session).await;
    let target = SearchHitRef {
        history_id: newest.history_id.clone(),
        item_id: "two".parse().expect("item"),
        place: 2.into(),
        revision: 2.into(),
    };
    let around = with_queue(
        connection
            .page(
                &reader,
                page_request(&session, PageSelector::Around { target }),
            )
            .await,
        &[second_entry(1, WaitingPromptState::Queued)],
    );
    assert_ne!(around.pin_id, newest.pin_id);
    assert_eq!(around.as_of.get(), 6);
    assert_eq!(around.hit, Some(HitMatch::Unchanged));
    assert_eq!(around.items, [reply("two", 2, "at hit")]);

    let command = CommandEvent::QueuePaused {
        waiting_reason: None,
        reason: QueuePauseReason::UserInterrupt,
    };
    assert_eq!(
        rig.save_command(
            &session,
            "",
            vec![SessionLogEventPayload::Command { command }]
        )
        .await,
        7
    );
    assert_held_queue(
        pinned_reads(&connection, &reader, &session, &newest).await,
        &newest,
        &original_queue(),
    );
    assert_held_queue(
        pinned_reads(&connection, &reader, &session, &around).await,
        &around,
        &[second_entry(1, WaitingPromptState::Queued)],
    );

    let now = [second_entry(2, WaitingPromptState::Paused)];
    let fresh = with_queue(newest_page(&connection, &reader, &session, 1).await, &now);
    assert_eq!(fresh.as_of.get(), 7);
    assert_eq!(fresh.history_id, newest.history_id);
    let inspect = connection
        .inspect(
            &reader,
            InspectRequest {
                side_lease_id: None,
                address: session.address.clone(),
                read_version: ReadContractVersion::SERVED,
            },
        )
        .await;
    assert_eq!(
        with_queue(inspect, &now).readiness,
        SessionReadiness::Live {
            history_id: fresh.history_id,
            saved_head: 7.into(),
            router_run_id: rig.run_id(),
        }
    );
}

#[tokio::test]
async fn a_read_at_290_seconds_keeps_the_queue_without_extending_the_pin() {
    let rig = Rig::open().await;
    let session = session_with_queue(&rig).await;
    let reader = ticket_reader(person(2), &[&workspace(1)]);
    let connection = rig.connect();
    let pin = with_queue(
        newest_page(&connection, &reader, &session, 1).await,
        &original_queue(),
    );
    claim_first(&rig, &session).await;
    rig.clock
        .advance(Duration::from_secs(290))
        .expect("advance");
    assert_held_queue(
        pinned_reads(&connection, &reader, &session, &pin).await,
        &pin,
        &original_queue(),
    );
    for seconds in [10, 1] {
        rig.clock
            .advance(Duration::from_secs(seconds))
            .expect("advance");
        ended_without_queue(
            pinned_reads(&connection, &reader, &session, &pin).await,
            start_again(&session),
        );
        let fresh = with_queue(
            newest_page(&connection, &reader, &session, 1).await,
            &[second_entry(1, WaitingPromptState::Queued)],
        );
        assert_eq!(fresh.as_of.get(), 6);
    }
}

#[tokio::test]
async fn restart_drops_the_pin_and_pauses_both_waiting_prompts() {
    let rig = Rig::open().await;
    let session = session_with_queue(&rig).await;
    let reader = ticket_reader(person(2), &[&workspace(1)]);
    let connection = rig.connect();
    let pin = with_queue(
        newest_page(&connection, &reader, &session, 1).await,
        &original_queue(),
    );
    drop(connection);
    let rig = rig.restart(true).await;
    let connection = rig.connect();
    ended_without_queue(
        pinned_reads(&connection, &reader, &session, &pin).await,
        start_again(&session),
    );
    let fresh = with_queue(
        newest_page(&connection, &reader, &session, 1).await,
        &[
            first_entry(2, WaitingPromptState::Paused),
            second_entry(2, WaitingPromptState::Paused),
        ],
    );
    assert_eq!(fresh.history_id, pin.history_id);
    assert_eq!(fresh.as_of.get(), 6);
}

#[tokio::test]
async fn another_authorized_person_on_the_same_connection_cannot_read_the_pin() {
    let rig = Rig::open().await;
    let session = session_with_queue(&rig).await;
    let reader = ticket_reader(person(2), &[&workspace(1)]);
    let other = ticket_reader(person(3), &[&workspace(1)]);
    let connection = rig.connect();
    let pin = with_queue(
        newest_page(&connection, &reader, &session, 1).await,
        &original_queue(),
    );
    claim_first(&rig, &session).await;
    with_queue(
        newest_page(&connection, &other, &session, 1).await,
        &[second_entry(1, WaitingPromptState::Queued)],
    );
    ended_without_queue(
        pinned_reads(&connection, &other, &session, &pin).await,
        start_again(&session),
    );
    assert_held_queue(
        pinned_reads(&connection, &reader, &session, &pin).await,
        &pin,
        &original_queue(),
    );
}

#[derive(Clone, Copy, Debug)]
enum Withdrawal {
    Advance(Advance),
    FeedLost,
}

async fn check_withdrawal(change: Withdrawal) {
    let rig = Rig::open().await;
    let session = session_with_queue(&rig).await;
    let a = workspace(1);
    let reader = ticket_reader(person(2), &[&a]);
    let connection = rig.connect();
    let pin = with_queue(
        newest_page(&connection, &reader, &session, 1).await,
        &original_queue(),
    );
    claim_first(&rig, &session).await;

    // Each path would still disclose the claimed entry if its gate were bypassed.
    let answers = pinned_reads(&connection, &reader, &session, &pin).await;
    for encoded in [
        serde_json::to_string(&answers.0),
        serde_json::to_string(&answers.1),
        serde_json::to_string(&answers.2),
    ] {
        let wire = encoded.expect("encoded positive control");
        assert!(wire.contains("run the tests next") && wire.contains("row-3"));
        assert!(wire.contains(SECOND_TEXT) && wire.contains(SECOND_ALIAS));
    }
    assert_held_queue(answers, &pin, &original_queue());

    let hold = rig.gate.release_hold().hold().await;
    let (prepared, ()) = tokio::join!(pinned_reads(&connection, &reader, &session, &pin), async {
        rig.gate.release_hold().until_waiting(3).await;
        match change {
            Withdrawal::Advance(advance) => advance.apply(&rig, &a),
            Withdrawal::FeedLost => rig.gate.authority_lost(),
        }
        drop(hold);
    });
    ended_without_queue(prepared, SessionReadEnding::Refused);
    ended_without_queue(
        pinned_reads(&connection, &reader, &session, &pin).await,
        SessionReadEnding::Refused,
    );

    // A renewed ticket authorizes a fresh page. It cannot replace the pin's own fence.
    let renewed = match change {
        Withdrawal::Advance(advance) => advance.renewed(&a, &workspace(2)),
        Withdrawal::FeedLost => {
            let mut binding = fixture_ticket_binding();
            binding.feed_epoch = "01a22cde-9655-7901-9dfd-3bd58f3b9002"
                .parse()
                .expect("new feed");
            rig.gate.authority_ready(binding.feed_epoch.clone());
            bound_ticket_reader(person(2), &[&a], binding)
        }
    };
    with_queue(
        newest_page(&connection, &renewed, &session, 1).await,
        &[second_entry(1, WaitingPromptState::Queued)],
    );
    ended_without_queue(
        pinned_reads(&connection, &renewed, &session, &pin).await,
        SessionReadEnding::Refused,
    );
}

#[tokio::test]
async fn lost_authority_cuts_prepared_and_later_queue_replies_even_after_renewal() {
    for change in [
        Withdrawal::Advance(Advance::WorkspaceAuthEpoch),
        Withdrawal::Advance(Advance::AllowanceGeneration),
        Withdrawal::Advance(Advance::PersonRevision),
        Withdrawal::Advance(Advance::OrganizationRevision),
        Withdrawal::FeedLost,
    ] {
        eprintln!("checking pinned queue on {change:?}");
        check_withdrawal(change).await;
    }
}

#[tokio::test]
async fn a_driver_pin_does_not_lend_its_version_or_rights_to_a_continuation() {
    use switchboard_session_log::WaitingEntryChange;
    use switchboard_session_payloads::WaitingReason;
    let rig = Rig::open().await;
    let session = session_with_queue(&rig).await;
    let driver = crate::support::ticket_driver(person(2), &[&workspace(1)]);
    let reader = ticket_reader(person(2), &[&workspace(1)]);
    let connection = rig.connect();
    let held = CommandEvent::EntryChanged {
        target_request_id: QUEUED.parse().unwrap(),
        change: WaitingEntryChange::Held {
            reason: WaitingReason::ContentUnsupported,
        },
    };
    rig.save_command(
        &session,
        QUEUED,
        vec![SessionLogEventPayload::Command { command: held }],
    )
    .await;
    let mut first = first_entry(2, WaitingPromptState::CannotBeSent);
    first.reason = Some(WaitingReason::ContentUnsupported);
    let claim = CommandEvent::Claimed {
        turn_id: None,
        admission_id: "uncertain".into(),
    };
    let orphan = CommandEvent::EntryChanged {
        target_request_id: SECOND.parse().unwrap(),
        change: WaitingEntryChange::Held {
            reason: WaitingReason::MayHaveBeenSent,
        },
    };
    let changed = rig
        .save_command(
            &session,
            SECOND,
            vec![
                SessionLogEventPayload::Command { command: claim },
                SessionLogEventPayload::Command { command: orphan },
            ],
        )
        .await;
    let mut second = second_entry(
        u32::try_from(changed).unwrap(),
        WaitingPromptState::MayHaveBeenSent,
    );
    second.reason = Some(WaitingReason::MayHaveBeenSent);
    let bad = "019f0000-0000-7000-8000-000000000103";
    rig.save_command(
        &session,
        bad,
        vec![queued_prompt_at(
            3,
            "damaged",
            "row-5",
            WaitingState::Queued,
        )],
    )
    .await;
    use sqlx::Connection as _;
    let mut db = sqlx::SqliteConnection::connect_with(
        &sqlx::sqlite::SqliteConnectOptions::new().filename(rig.log_path()),
    )
    .await
    .expect("fixture");
    sqlx::query("UPDATE session_waiting_prompts SET entry_version=0 WHERE request_id=?")
        .bind(bad)
        .execute(&mut db)
        .await
        .expect("damage");
    db.close().await.expect("close");
    let page = newest_page(&connection, &driver, &session, 1).await;
    assert!(matches!(&page,SessionCallResponse::Ok{unreadable_waiting:Some(n),..} if n.get()==1));
    let pin = with_queue(page, &[first.clone(), second.clone()]);
    for (principal, version, detailed) in [
        (&driver, ReadContractVersion::V1, false),
        (&reader, ReadContractVersion::V2, false),
        (&driver, ReadContractVersion::V2, true),
    ] {
        let expected = if detailed {
            vec![first.clone(), second.clone()]
        } else {
            vec![first_entry(2, WaitingPromptState::Paused)]
        };
        for selector in [
            PageSelector::OlderThan {
                pin_id: pin.pin_id.clone(),
                before: 2.into(),
            },
            PageSelector::NewerThan {
                pin_id: pin.pin_id.clone(),
                after: 2.into(),
            },
        ] {
            let mut request = page_request(&session, selector);
            request.read_version = version;
            let response = connection.page(principal, request).await;
            check_disclosure(
                &response,
                detailed,
                serde_json::to_value(&response).expect("wire"),
            );
            with_queue(response, &expected);
        }
        let approvals = connection
            .waiting_approvals(
                principal,
                WaitingApprovalsRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    pin_id: pin.pin_id.clone(),
                    read_version: version,
                },
            )
            .await;
        check_disclosure(
            &approvals,
            detailed,
            serde_json::to_value(&approvals).expect("wire"),
        );
        with_queue(approvals, &expected);
        let inspected = connection
            .inspect(
                principal,
                InspectRequest {
                    side_lease_id: None,
                    address: session.address.clone(),
                    read_version: version,
                },
            )
            .await;
        check_disclosure(
            &inspected,
            detailed,
            serde_json::to_value(&inspected).expect("wire"),
        );
        with_queue(inspected, &expected);
    }
}

fn check_disclosure<T>(response: &SessionCallResponse<T>, detailed: bool, wire: serde_json::Value) {
    let SessionCallResponse::Ok {
        unreadable_waiting,
        waiting_prompts,
        ..
    } = response
    else {
        panic!("expected list")
    };
    assert_eq!(
        unreadable_waiting.map(std::num::NonZeroU32::get),
        detailed.then_some(1)
    );
    if !detailed {
        let expected=br#"[{"requestId":"019f0000-0000-7000-8000-000000000101","version":2,"order":1,"state":"paused","preview":{"text":"run the tests next","cut":false},"displayAlias":"row-3"}]"#;
        assert_eq!(serde_json::to_vec(waiting_prompts).expect("list"), expected);

        assert!(wire.get("unreadableWaiting").is_none());
    }
}
