//! Review R1 regression proofs for DEL-12 (B4–B5):
//! - B4(a): delayed Router placement after turn end never adopts an already-finished echo.
//! - B4(b): uncached registration lookup resolves before taking `SessionHistory`, serializing
//!   `ItemOpened` ahead of any adopting Router `ItemFinished`.
//! - B5: `next_item_place` failure fails closed on both staging and Router placement without
//!   allocating place 0, then recovers at place >= FIRST_ITEM_PLACE.

use std::{num::NonZeroUsize, sync::Arc};

use collaboration_contracts::SessionEventHubError;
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
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        pub_handle
            .publish_commit(
                stamp(&fixture, 3),
                vec![drafted(&echo, user("hello")), completed(&echo)],
                0,
            )
            .await,
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        pub_handle
            .publish_commit(stamp(&fixture, 4), vec![finished("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Applied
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
        DurablePublicationOutcome::Applied
    );
    assert_eq!(
        first_pub
            .publish_commit(mk_stamp(2), vec![started("turn-1")], 0)
            .await,
        DurablePublicationOutcome::Applied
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
        DurablePublicationOutcome::Applied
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

/// B5: when `writer.next_item_place` fails (e.g. startup recovery not yet complete), BOTH
/// `stage_owner_commit` and `place_router_user_message` fail closed without mutating the
/// allocator or allocating place 0; once ready, both recover cleanly at place >= FIRST_ITEM_PLACE.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn b5_next_item_place_error_refuses_staging_and_router_placement_without_zero_place() {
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
    let pub_handle = DurablePublisher::for_hub_session(&hub, &session, inbox);
    let mk_stamp = |sequence| HubPublicationStamp {
        incarnation,
        sequence,
    };

    // Ensure the session history exists in the hub while the writer is still recovering.
    drop(hub.hold_history_for_test(session.clone()).await);
    let message = named(ItemFamily::AgentMessage, "msg-b5");

    // 1. Staging path fails closed promptly when `next_item_place` errors: arm the post-plan
    // pause hook so a bypassed B5 guard (mutant `m16`) trips `entered_after_plan` immediately
    // before blocking on startup recovery, while valid code fails closed in `lock_staging_history`
    // and resolves to `NotSaved` without any fixed yield count or wall-clock sleep.
    let (entered_after_plan, release_after_plan) = pub_handle.arm_after_plan_pause_for_test();
    let staged_task = tokio::spawn(pub_handle.publish_commit(
        mk_stamp(1),
        vec![drafted(&message, reply("before-ready"))],
        0,
    ));
    while !staged_task.is_finished() {
        if entered_after_plan.try_recv().is_ok() {
            staged_task.abort();
            let _ = release_after_plan.send(());
            panic!(
                "publish_commit bypassed B5 next_item_place failure and reached post-plan submit"
            );
        }
        tokio::task::yield_now().await;
    }
    let staged_outcome = staged_task.await.expect("staged task");
    assert_eq!(staged_outcome, DurablePublicationOutcome::NotSaved);
    assert!(
        writer.is_idle(),
        "refused staging before startup recovery must release its save reservation and leave writer idle"
    );
    // Pre-release the unused one-shot pause hook so step 3's post-recovery commit passes through.
    let _ = release_after_plan.send(());
    assert!(
        hub.typed_items_snapshot_live(&session)
            .await
            .expect("snapshot")
            .items
            .is_empty(),
        "staging failure must leave allocator untouched with zero items"
    );

    // 2. Router user message path also fails closed when `next_item_place` errors.
    let router_err = hub
        .place_router_user_message_live(
            &session,
            router_message("019f0000-0000-7000-8000-00000000b501", "turn-1", "hello"),
        )
        .await;
    assert!(
        matches!(router_err, Err(SessionEventHubError::Unavailable)),
        "expected Unavailable on next_item_place error: {router_err:?}"
    );
    assert!(
        hub.typed_items_snapshot_live(&session)
            .await
            .expect("snapshot")
            .items
            .is_empty(),
        "router placement failure must leave allocator untouched with zero items"
    );

    // 3. Once startup recovery completes, both paths seed >= FIRST_ITEM_PLACE (1, never 0).
    writer.run_startup_recovery().await.expect("repair");
    assert!(
        super::recovery::saved_payload_kinds(&writer, pub_handle.session_key())
            .await
            .is_empty(),
        "neither refused placement wrote an event before startup recovery"
    );
    assert_eq!(
        pub_handle.publish_rebase(mk_stamp(2), baseline()).await,
        DurablePublicationOutcome::Applied
    );
    let placed = hub
        .place_router_user_message_live(
            &session,
            router_message("019f0000-0000-7000-8000-00000000b501", "turn-1", "hello"),
        )
        .await
        .expect("router placement succeeds once ready");
    assert_eq!(placed.order.get(), FIRST_ITEM_PLACE);

    assert_eq!(
        pub_handle
            .publish_commit(
                mk_stamp(3),
                vec![
                    started("turn-1"),
                    drafted(&message, reply("after-ready")),
                    completed(&message),
                ],
                0,
            )
            .await,
        DurablePublicationOutcome::Applied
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
    stop.cancel();
}
