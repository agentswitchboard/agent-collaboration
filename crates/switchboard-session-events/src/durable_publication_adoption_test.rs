//! Review R1 regression proofs for DEL-12 (B4–B5):
//! - B4(a): delayed Router placement after turn end never adopts an already-finished echo.
//! - B4(b): uncached registration lookup resolves before taking `SessionHistory`, serializing
//!   `ItemOpened` ahead of any adopting Router `ItemFinished`.
//! - B5: both staging and Router placement retry a failed place read without allocating place 0.

use router_clock::ClockNow as _;
use std::{num::NonZeroUsize, sync::Arc};

use message_board::SessionRef;
use router_clock::RuntimeClock;
use session_event_model::{DraftItemBody, ItemFamily};
use switchboard_session_log::{FIRST_ITEM_PLACE, SessionLogEventPayload};
use switchboard_session_payloads::{BoundedText, FirstSeenAtMs, Item, ItemBody, UserBody};

use tokio_util::sync::CancellationToken;

use super::{
    baseline, fixed_v7, fixture, log_key, publisher,
    recovery::{completed, drafted, finished, named, reply, saved_item_events},
    stamp, started,
};
use crate::{
    DurablePublicationOutcome, DurablePublisher, ProviderSessionEventHub, RecordingBudget,
    RouterUserMessage, SessionLogWriter, owner_inbox::HubPublicationStamp, session_log_key,
};

fn user(text: &str) -> DraftItemBody {
    DraftItemBody::User(UserBody::Message {
        text: BoundedText::whole(text),
        sender: String::new(),
        display_alias: None,
        body_ref: None,
    })
}

fn router_message(id: &str, turn: &str, text: &str) -> RouterUserMessage {
    RouterUserMessage {
        item_id: id.parse().expect("item id"),
        turn: turn.parse().expect("turn id"),
        text: BoundedText::whole(text),
        sender: "owner".to_owned(),
        display_alias: None,
        body_ref: None,
        first_seen_at_ms: FirstSeenAtMs::try_from(1_000).expect("first seen"),
        echo_match_text: text.to_owned(),
    }
}

/// B4(a): a delayed `place_router_user_message` after `TurnEnded` already finished the agent echo
/// MUST allocate a fresh ID/place instead of adopting the finished echo, so the command owner's
/// `ItemFinished` save succeeds without `ItemNotOpen`.
#[tokio::test]
async fn b4a_delayed_router_placement_after_turn_end_never_adopts_finished_echo() {
    let fixture = fixture(8).await;
    let pub_handle = publisher(&fixture);
    let echo = named(ItemFamily::UserMessage, "echo-b4a");
    pub_handle
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        pub_handle
            .publish_commit(
                stamp(&fixture, 3),
                vec![drafted(&echo, user("hello")), completed(&echo)],
                0,
            )
            .await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 4), vec![finished("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    let before = saved_item_events(&fixture.writer, &log_key()).await;
    assert_eq!(before.len(), 2);
    let (echo_id, echo_place) = (before[0].1.clone(), before[0].2);
    assert_eq!(before[1], ("finished", echo_id.clone(), echo_place));

    // Delayed Router placement arrives after the adapter already finished the echo at turn end.
    let fresh_id = "019f0000-0000-7000-8000-00000000b401";
    let placed = fixture
        .hub
        .place_router_user_message_live(
            &fixture.session,
            router_message(fresh_id, "turn-1", "hello"),
        )
        .await
        .expect("fresh placement succeeds");
    assert_eq!(placed.id.as_str(), fresh_id);
    assert_ne!(placed.id.as_str(), echo_id.as_str());
    assert!(placed.order.get() > echo_place);

    // Command owner's real ItemFinished save succeeds with zero ItemNotOpen.
    let router_item = Item {
        id: placed.id.clone(),
        turn: Some("turn-1".parse().expect("turn")),
        order: placed.order,
        first_seen_at_ms: placed.first_seen_at_ms,
        body: ItemBody::User {
            body: UserBody::Message {
                text: BoundedText::whole("hello"),
                sender: "owner".to_owned(),
                display_alias: None,
                body_ref: None,
            },
        },
    };
    fixture
        .writer
        .commit_events(
            log_key(),
            None,
            vec![
                fixture
                    .writer
                    .new_event(SessionLogEventPayload::ItemFinished { item: router_item }),
            ],
        )
        .await
        .expect("command owner ItemFinished succeeds without ItemNotOpen");
    assert_eq!(
        saved_item_events(&fixture.writer, &log_key()).await,
        [
            ("opened", echo_id.clone(), echo_place),
            ("finished", echo_id, echo_place),
            ("finished", fresh_id.to_owned(), placed.order.get()),
        ]
    );
}

/// B4(b): on an uncached registration (`NeedsLookup`), resolving the lookup before acquiring
/// `SessionHistory` keeps `SessionHistory` held from staging through `ItemOpened` submission, so
/// a concurrent Router placement paused right after visibility checking never commits `ItemFinished`
/// ahead of `ItemOpened`.
#[tokio::test]
async fn b4b_uncached_registration_lookup_serializes_item_opened_ahead_of_router_adoption() {
    let registration_lookup =
        Arc::new(crate::registration_scope_test::GateableRegistrationScopeLookup::default());
    let clock: Arc<dyn RuntimeClock> =
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let root = tempfile::tempdir().expect("session log directory");
    let (writer, writer_task) = SessionLogWriter::open(
        &root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        Arc::clone(&clock),
        RecordingBudget::default(),
    )
    .await
    .expect("session log");
    writer.run_startup_recovery().await.expect("repair");
    let stop = CancellationToken::new();
    tokio::spawn(writer_task.run(stop.clone()));
    let hub = Arc::new(
        ProviderSessionEventHub::new(clock, registration_lookup.clone())
            .with_session_log(Arc::clone(&writer)),
    );
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_v7(11), "endpointId": "claude-local"},
        "sessionId": fixed_v7(12),
    }))
    .expect("session");
    let (inbox, inbox_task) = hub.owner_inbox(session.clone(), NonZeroUsize::new(8).expect("cap"));
    let incarnation = fixed_v7(13);
    inbox.install_incarnation(None, incarnation).expect("owner");
    tokio::spawn(inbox_task.expect("inbox").run(stop.clone()));
    let key = session_log_key(&session);
    let mk_stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };

    let first_pub = DurablePublisher::for_hub_session(&hub, &session, inbox.clone());
    assert_eq!(
        first_pub.publish_rebase(mk_stamp(1), baseline()).await,
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        first_pub
            .publish_commit(mk_stamp(2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Shown
    );
    // Fresh publisher has an uncached registration (`RegistrationForSave::NeedsLookup`).
    let uncached_pub = DurablePublisher::for_hub_session(&hub, &session, inbox);

    // Placement has already passed `loaded_history` (paused right after visibility checking).
    let loaded_history = hub
        .loaded_history_for_router_placement_test(&session)
        .await
        .expect("visible history");

    // Hold `registration_lookup` so the uncached registration lookup blocks, then spawn the echo.
    // Before B4(b), `echo_task` staged the echo, dropped `SessionHistory`, and parked on
    // `registration_lookup` before submitting `ItemOpened`, letting placement adopt the unsubmitted
    // echo and commit `ItemFinished` ahead of `ItemOpened` (triggering `ItemAlreadyExists`).
    let held_lookup = registration_lookup.hold_lookup().await;
    let echo = named(ItemFamily::UserMessage, "echo-b4b");
    let echo_task = tokio::spawn(uncached_pub.publish_commit(
        mk_stamp(3),
        vec![drafted(&echo, user("hello")), completed(&echo)],
        0,
    ));
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }

    let placed = hub
        .place_router_user_message_after_visibility_test(
            &session,
            &loaded_history,
            router_message("019f0000-0000-7000-8000-00000000b402", "turn-1", "hello"),
        )
        .await
        .expect("placement succeeds");
    // Command owner immediately saves ItemFinished while `registration_lookup` is still held.
    let router_item = Item {
        id: placed.id.clone(),
        turn: Some("turn-1".parse().expect("turn")),
        order: placed.order,
        first_seen_at_ms: placed.first_seen_at_ms,
        body: ItemBody::User {
            body: UserBody::Message {
                text: BoundedText::whole("hello"),
                sender: "owner".to_owned(),
                display_alias: None,
                body_ref: None,
            },
        },
    };
    writer
        .commit_events(
            key.clone(),
            None,
            vec![writer.new_event(SessionLogEventPayload::ItemFinished { item: router_item })],
        )
        .await
        .expect("command owner ItemFinished succeeds");

    // Release `registration_lookup`: echo_task finishes cleanly without ItemAlreadyExists/ItemNotOpen.
    drop(held_lookup);
    assert_eq!(
        echo_task.await.expect("join echo"),
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        saved_item_events(&writer, &key).await,
        [(
            "finished",
            placed.id.as_str().to_owned(),
            placed.order.get()
        )],
        "Router placement and echo produce exactly one finished item with no collision"
    );
    stop.cancel();
}

/// B5: both original operations resume, with the Router message getting the first place.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b5_next_item_place_error_retries_staging_and_router_placement_without_zero_place() {
    let manual_clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let clock: Arc<dyn RuntimeClock> = manual_clock.clone();
    let root = tempfile::tempdir().expect("session log directory");
    let (writer, writer_task) = SessionLogWriter::open(
        &root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        Arc::clone(&clock),
        RecordingBudget::default(),
    )
    .await
    .expect("session log");
    // Deliberately do NOT run `run_startup_recovery()` yet so `next_item_place` returns `Err(Recovering)`.
    let stop = CancellationToken::new();
    tokio::spawn(writer_task.run(stop.clone()));
    let hub = Arc::new(
        ProviderSessionEventHub::new(
            clock,
            Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
        )
        .with_session_log(Arc::clone(&writer)),
    );
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_v7(21), "endpointId": "claude-local"},
        "sessionId": fixed_v7(22),
    }))
    .expect("session");
    let (inbox, inbox_task) = hub.owner_inbox(session.clone(), NonZeroUsize::new(8).expect("cap"));
    let incarnation = fixed_v7(23);
    inbox.install_incarnation(None, incarnation).expect("owner");
    tokio::spawn(inbox_task.expect("inbox").run(stop.clone()));
    let pub_handle = DurablePublisher::for_hub_session(&hub, &session, inbox.clone());
    let mk_stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };

    // A baseline in the inbox makes the original commit's stamp eligible once the log recovers.
    inbox
        .try_offer(crate::owner_inbox::HubPublication::Rebase {
            stamp: mk_stamp(1),
            baseline: Box::new(baseline()),
        })
        .expect("baseline")
        .await
        .expect("receipt")
        .expect("applied");
    let retry = std::time::Duration::from_millis(50);
    let router_deadline = manual_clock.monotonic_now().after(retry);
    let mut placement = std::pin::pin!(hub.place_router_user_message_live(
        &session,
        router_message("019f0000-0000-7000-8000-00000000b501", "turn-1", "hello"),
    ));
    super::within_steps("Router waits for the next place", async {
        tokio::select! {
            result = &mut placement => panic!("placement ended during the read error: {result:?}"),
            () = manual_clock.not_due_check_now(router_deadline) => {}
        }
    })
    .await;
    // Stagger the retries so the Router gets its place before the agent batch resumes.
    let stagger = std::time::Duration::from_millis(1);
    manual_clock.advance(stagger).expect("stagger retries");
    let message = named(ItemFamily::AgentMessage, "msg-b5");
    let (entered_after_plan, release_after_plan) = pub_handle.arm_after_plan_pause_for_test();
    let staged_task = tokio::spawn(pub_handle.publish_commit(
        mk_stamp(2),
        vec![
            started("turn-1"),
            drafted(&message, reply("before-ready")),
            completed(&message),
        ],
        0,
    ));
    let deadline = manual_clock.monotonic_now().after(retry);
    super::within_steps("next place retry", async {
        while !manual_clock.has_not_due_check_now(deadline) {
            assert!(
                !staged_task.is_finished(),
                "failed place read abandoned the save"
            );
            assert!(
                entered_after_plan.try_recv().is_err(),
                "planned without a place floor"
            );
            tokio::task::yield_now().await;
        }
    })
    .await;
    assert!(!writer.is_idle());
    assert_eq!(pub_handle.saves().status().unsaved, 1);
    release_after_plan
        .send(())
        .expect("allow planning after recovery");
    assert!(
        hub.typed_items_snapshot_live(&session)
            .await
            .expect("snapshot")
            .items
            .is_empty(),
        "staging failure must leave allocator untouched with zero items"
    );

    // Once recovery completes, place the Router item before the original save retries.
    writer.run_startup_recovery().await.expect("repair");
    assert!(
        super::recovery::saved_payload_kinds(&writer, pub_handle.session_key())
            .await
            .is_empty(),
        "no placement wrote an event before startup recovery"
    );
    assert!(futures_util::poll!(&mut placement).is_pending());
    manual_clock.advance(retry - stagger).expect("Router retry");
    let placed = super::within_steps("original Router message retries", placement)
        .await
        .expect("router placement succeeds once ready");
    assert_eq!(placed.order.get(), FIRST_ITEM_PLACE);
    assert_eq!(placed.id.as_str(), "019f0000-0000-7000-8000-00000000b501");
    assert!(!staged_task.is_finished());

    manual_clock.advance(stagger).expect("agent retry");
    let outcome = super::within_steps("original batch retries", staged_task)
        .await
        .expect("staged task");
    assert_eq!(outcome, DurablePublicationOutcome::Shown);
    let status = pub_handle.saves().status();
    assert_eq!((status.unsaved, status.lost), (0, 0));
    assert!(writer.is_idle());
    assert_eq!(
        super::recovery::saved_payload_kinds(&writer, pub_handle.session_key()).await,
        ["turnStarted", "itemFinished"]
    );
    let items = hub
        .typed_items_snapshot_live(&session)
        .await
        .expect("snapshot")
        .items;
    let agent_item = items
        .iter()
        .find(|item| item.id != placed.id)
        .expect("agent item placed");
    assert!(
        agent_item.order.get() > FIRST_ITEM_PLACE,
        "agent item placed after Router item (>= FIRST_ITEM_PLACE): {:?}",
        agent_item.order
    );
    assert_eq!(
        saved_item_events(&writer, pub_handle.session_key()).await,
        [(
            "finished",
            agent_item.id.as_str().to_owned(),
            agent_item.order.get()
        )]
    );
    stop.cancel();
}
