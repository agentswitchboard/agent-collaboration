//! Where the typed view places items once the session has a log: never below the log's first
//! place, where a reader's baseline would miss them, and never below a place an earlier run
//! already saved.

use session_event_model::{ItemFamily, TypedItemFact};
use switchboard_session_log::{
    FIRST_ITEM_PLACE, PlaceWindow, SessionLogEventPayload, SessionLogSessionInput,
};
use switchboard_session_payloads::{
    BoundedText, FirstSeenAtMs, Item, ItemBody, ItemOrder, SessionBody, UserBody,
};

use super::super::{baseline, fixture, log_key, publisher, stamp, started};
use super::{completed, drafted, named, reply};
use crate::{DurablePublicationOutcome, owner_inbox::HubPublicationFact};

/// A fresh session's first item, saved before the session had a log, takes the log's first
/// place, so a reader's baseline (every place after 0) holds it.
#[tokio::test]
async fn a_sessions_first_item_takes_the_logs_first_place_and_a_baseline_shows_it() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    let note = named(ItemFamily::SessionNote, "commands");
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;

    let outcome = publisher
        .publish_commit(
            stamp(&fixture, 2),
            vec![
                drafted(
                    &note,
                    session_event_model::DraftItemBody::Session(SessionBody::Notice {
                        text: "review".to_owned(),
                    }),
                ),
                HubPublicationFact::Item(TypedItemFact::Completed { correlation: note }),
            ],
            0,
        )
        .await;
    let head = fixture
        .writer
        .head(&log_key())
        .await
        .expect("head")
        .expect("the save gave the session its log");
    let baseline_items = fixture
        .writer
        .items_as_of(
            &head.history_id,
            switchboard_session_log::ItemCut {
                event_number: head.newest_event_number,
                last_item_place: head.last_item_place,
            },
            PlaceWindow::Newer {
                after: 0,
                limit: 10,
            },
        )
        .await
        .expect("baseline read");

    assert_eq!(outcome, DurablePublicationOutcome::Shown);
    let [first] = baseline_items.as_slice() else {
        panic!("the baseline holds the session's first item: {baseline_items:?}");
    };
    assert_eq!(first.place, FIRST_ITEM_PLACE);
}

#[tokio::test]
async fn items_after_a_restart_take_places_after_every_place_the_log_already_holds() {
    use std::{num::NonZeroUsize, sync::Arc};

    use router_clock::{ManualClock, RuntimeClock};

    use tokio_util::sync::CancellationToken;

    use crate::{
        DurablePublisher, ProviderSessionEventHub, RecordingBudget, RegistrationLookup,
        SessionLogWriter, durable_publication::session_log_input,
    };

    let root = tempfile::tempdir().expect("session log directory");
    let log_path = root
        .path()
        .join(switchboard_session_log::SESSION_LOG_FILE_NAME);
    let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": "019f0000-0000-7000-8000-00000000b001", "endpointId": "claude-local"},
        "sessionId": "019f0000-0000-7000-8000-00000000b002",
    }))
    .expect("session");
    let session_input = session_log_input(&session);
    let session_key = session_input.session_key.clone();
    let clock: Arc<dyn RuntimeClock> = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));

    // First run: save an item at place 7, then cleanly stop and drop the writer.
    {
        let (first_writer, first_task) =
            SessionLogWriter::open(&log_path, Arc::clone(&clock), RecordingBudget::default())
                .await
                .expect("first session log");
        first_writer
            .run_startup_recovery()
            .await
            .expect("first startup repair");
        let first_stop = CancellationToken::new();
        let first_handle = tokio::spawn(first_task.run(first_stop.clone()));
        let earlier = Item {
            id: "earlier".parse().expect("item id"),
            turn: None,
            order: ItemOrder::from(7),
            first_seen_at_ms: FirstSeenAtMs::try_from(0_u64).expect("time"),
            body: ItemBody::User {
                body: UserBody::Message {
                    text: BoundedText::whole("from the last run"),
                    sender: String::new(),
                    display_alias: None,
                    body_ref: None,
                },
            },
        };
        first_writer
            .commit_events(
                session_key.clone(),
                Some(SessionLogSessionInput {
                    session_key: session_key.clone(),
                    agent_kind: None,
                    agent_session_id: None,
                }),
                vec![
                    first_writer.new_event(SessionLogEventPayload::ItemFinished { item: earlier }),
                ],
            )
            .await
            .expect("an item saved by an earlier run");
        first_stop.cancel();
        first_handle.await.expect("first writer stopped");
        first_writer
            .close_when_last()
            .await
            .expect("first log closed");
    }

    // Second run: reopen a brand-new SessionLogWriter over the same SQLite root with a fresh hub.
    let (reopened_writer, reopened_task) =
        SessionLogWriter::open(&log_path, Arc::clone(&clock), RecordingBudget::default())
            .await
            .expect("reopened session log");
    reopened_writer
        .run_startup_recovery()
        .await
        .expect("reopened startup repair");
    let stop = CancellationToken::new();
    let _stop = stop.clone().drop_guard();
    tokio::spawn(reopened_task.run(stop.child_token()));

    let hub = Arc::new(ProviderSessionEventHub::new(
        clock,
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    ));
    let incarnation: uuid::Uuid = "019f0000-0000-7000-8000-00000000b003"
        .parse()
        .expect("incarnation");
    let (inbox, inbox_task) =
        hub.owner_inbox(session.clone(), NonZeroUsize::new(8).expect("capacity"));
    inbox
        .install_incarnation(None, incarnation)
        .expect("install owner");
    tokio::spawn(inbox_task.expect("inbox worker").run(stop.clone()));

    let publisher = DurablePublisher::new(
        inbox,
        Some(Arc::clone(&reopened_writer)),
        session_input,
        RegistrationLookup::new(Arc::downgrade(&hub), session.clone()),
    );
    let stamp_at = |sequence| crate::owner_inbox::HubPublicationStamp {
        incarnation,
        sequence,
    };
    let note = named(ItemFamily::AgentMessage, "after-restart");
    publisher.publish_rebase(stamp_at(1), baseline()).await;

    let outcome = publisher
        .publish_commit(
            stamp_at(2),
            vec![
                started("turn-1"),
                drafted(&note, reply("new")),
                completed(&note),
            ],
            0,
        )
        .await;
    let shown = hub
        .typed_items_snapshot_live(&session)
        .await
        .expect("typed items");
    let head = reopened_writer
        .head(&session_key)
        .await
        .expect("head")
        .expect("reopened history head");
    let saved: Vec<(&'static str, String, u64)> = reopened_writer
        .events_after(&head.history_id, 0, 100)
        .await
        .expect("reopened events")
        .into_iter()
        .filter_map(|event| match event.record.payload {
            SessionLogEventPayload::ItemOpened { item } => Some(("opened", item)),
            SessionLogEventPayload::ItemFinished { item } => Some(("finished", item)),
            SessionLogEventPayload::ItemCorrected { item } => Some(("corrected", item)),
            SessionLogEventPayload::ItemInterrupted { item } => Some(("interrupted", item)),
            _ => None,
        })
        .map(|(kind, item)| (kind, item.id.as_str().to_owned(), item.order.get()))
        .collect();

    assert_eq!(outcome, DurablePublicationOutcome::Shown);
    let [new_item] = shown.items.as_slice() else {
        panic!("one item is shown: {:?}", shown.items);
    };
    assert!(
        new_item.order.get() > 7,
        "the new item sorts after the saved one across writer reopen: {}",
        new_item.order.get()
    );
    assert_eq!(
        saved,
        vec![
            ("finished", "earlier".to_owned(), 7),
            (
                "finished",
                new_item.id.as_str().to_owned(),
                new_item.order.get()
            ),
        ]
    );
}

#[tokio::test]
async fn wait_for_settings_observes_a_setting_batch_queued_behind_an_item_save() {
    use std::{num::NonZeroUsize, sync::Arc, time::Duration};

    use router_clock::{ClockInstant, ManualClock, RuntimeClock};
    use session_event_model::{SessionEvent, SessionSettings};

    use tokio_util::sync::CancellationToken;

    use crate::{
        DurablePublisher, ProviderSessionEventHub, RecordingBudget, RegistrationLookup,
        SessionLogWriter, durable_publication::session_log_input,
    };

    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let runtime_clock: Arc<dyn RuntimeClock> = clock.clone();
    let hub = Arc::new(ProviderSessionEventHub::new(
        Arc::clone(&runtime_clock),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
    ));
    let root = tempfile::tempdir().expect("session log directory");
    let (writer, writer_task) = SessionLogWriter::open(
        &root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        runtime_clock,
        RecordingBudget::default(),
    )
    .await
    .expect("session log");
    writer.run_startup_recovery().await.expect("startup repair");
    let stop = CancellationToken::new();
    let _stop = stop.clone().drop_guard();
    tokio::spawn(writer_task.run(stop.child_token()));

    let session: message_board::SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": "019f0000-0000-7000-8000-00000000a001", "endpointId": "claude-local"},
        "sessionId": "019f0000-0000-7000-8000-00000000a002",
    }))
    .expect("session");
    let incarnation: uuid::Uuid = "019f0000-0000-7000-8000-00000000a003"
        .parse()
        .expect("incarnation");
    let (inbox, task) = hub.owner_inbox(session.clone(), NonZeroUsize::new(8).expect("capacity"));
    inbox
        .install_incarnation(None, incarnation)
        .expect("install owner");
    tokio::spawn(task.expect("inbox worker").run(stop.clone()));
    let publisher = DurablePublisher::new(
        inbox,
        Some(writer),
        session_log_input(&session),
        RegistrationLookup::new(Arc::downgrade(&hub), session.clone()),
    );
    let stamp_at = |sequence| crate::owner_inbox::HubPublicationStamp {
        incarnation,
        sequence,
    };
    let latest_settings = |snapshot: &[collaboration_contracts::HubEvent]| {
        snapshot.iter().rev().find_map(|event| match &event.event {
            SessionEvent::SettingsChanged { settings } => Some(settings.clone()),
            _ => None,
        })
    };

    let old_settings = SessionSettings {
        model: Some("old".to_owned()),
        ..SessionSettings::default()
    };
    let new_settings = SessionSettings {
        model: Some("new".to_owned()),
        ..SessionSettings::default()
    };
    let mut initial = baseline();
    initial.settings = Some(old_settings.clone());
    publisher.publish_rebase(stamp_at(1), initial).await;

    // 1. While old_settings is active, wait_for_settings must stay pending until the injected
    //    clock passes its deadline, and then return false.
    let wait = Duration::from_secs(10);
    let mut timed_out = tokio::spawn({
        let hub = Arc::clone(&hub);
        let session = session.clone();
        let expected = new_settings.clone();
        async move { hub.wait_for_settings(&session, &expected, wait).await }
    });
    tokio::select! {
        result = &mut timed_out => {
            panic!("wait_for_settings must not resolve before deadline while old_settings is active: {result:?}");
        }
        () = clock.not_due_check_now(ClockInstant::ZERO.after(wait)) => {}
    }
    clock
        .advance(Duration::from_secs(5))
        .expect("advance half deadline");
    tokio::task::yield_now().await;
    assert!(
        !timed_out.is_finished(),
        "wait_for_settings stays pending before its deadline"
    );
    clock
        .advance(Duration::from_secs(5))
        .expect("advance past deadline");
    assert!(
        !timed_out.await.expect("timeout task"),
        "wait_for_settings returns false when the deadline elapses before new_settings applies"
    );

    // 2. Spawned ahead of an item save and a queued settings batch, wait_for_settings stays
    //    pending through the item save and resolves true only once new_settings is in the hub.
    let mut waiter = tokio::spawn({
        let hub = Arc::clone(&hub);
        let session = session.clone();
        let expected = new_settings.clone();
        async move { hub.wait_for_settings(&session, &expected, wait).await }
    });
    tokio::select! {
        result = &mut waiter => {
            panic!("wait_for_settings must not resolve before new_settings is published: {result:?}");
        }
        () = clock.not_due_check_now(ClockInstant::ZERO.after(Duration::from_secs(20))) => {}
    }

    let first_note = named(ItemFamily::SessionNote, "commands-1");
    let first_outcome = publisher
        .publish_commit(
            stamp_at(2),
            vec![
                drafted(
                    &first_note,
                    session_event_model::DraftItemBody::Session(SessionBody::Notice {
                        text: "review-1".to_owned(),
                    }),
                ),
                HubPublicationFact::Item(TypedItemFact::Completed {
                    correlation: first_note,
                }),
            ],
            0,
        )
        .await;
    assert_eq!(first_outcome, DurablePublicationOutcome::Shown);
    tokio::task::yield_now().await;
    assert!(
        !waiter.is_finished(),
        "an unrelated item save must not satisfy wait_for_settings"
    );

    let second_note = named(ItemFamily::SessionNote, "commands-2");
    let save_note = publisher.publish_commit(
        stamp_at(3),
        vec![
            drafted(
                &second_note,
                session_event_model::DraftItemBody::Session(SessionBody::Notice {
                    text: "review-2".to_owned(),
                }),
            ),
            HubPublicationFact::Item(TypedItemFact::Completed {
                correlation: second_note,
            }),
        ],
        0,
    );
    let publish_settings = publisher.publish_commit(
        stamp_at(4),
        vec![HubPublicationFact::Event(SessionEvent::SettingsChanged {
            settings: new_settings.clone(),
        })],
        0,
    );
    let save_task = tokio::spawn(save_note);
    let settings_task = tokio::spawn(publish_settings);

    assert!(
        waiter.await.expect("waiter task"),
        "wait_for_settings resolves true once the queued setting change applies"
    );
    let attachment = hub
        .attach_loaded_live(&session)
        .await
        .expect("hub attachment");
    assert_eq!(
        latest_settings(&attachment.snapshot),
        Some(new_settings.clone()),
        "the hub snapshot already holds new_settings at the moment wait_for_settings resolves"
    );
    assert_eq!(
        save_task.await.expect("save task"),
        DurablePublicationOutcome::Shown
    );
    assert_eq!(
        settings_task.await.expect("settings task"),
        DurablePublicationOutcome::Shown
    );

    // 3. Already-applied settings return true immediately (even with a zero wait).
    assert!(
        hub.wait_for_settings(&session, &new_settings, Duration::ZERO)
            .await,
        "already-applied settings return immediately"
    );
}

fn pending_tool(command: &str) -> HubPublicationFact {
    use session_event_model::DraftItemBody;
    use switchboard_session_payloads::{AssistantBody, ToolAction, ToolState};
    let DraftItemBody::Assistant(AssistantBody::ToolCall { mut call }) = super::tool_output("")
    else {
        panic!("tool")
    };
    call.state = ToolState::Pending;
    call.action = ToolAction::Shell {
        command: BoundedText::whole(command),
        folder: None,
    };
    drafted(
        &named(ItemFamily::ToolCall, "agent-call"),
        DraftItemBody::Assistant(AssistantBody::ToolCall { call }),
    )
}

async fn open_tool_wait(
    fixture: &super::ClosureFixture,
) -> switchboard_session_log::SessionLogEventId {
    fixture
        .writer
        .force_wait_open(
            crate::session_log_input(&fixture.session),
            crate::ApprovalWaitRecord {
                private_ref: "wait".into(),
                turn_id: Some("turn-1".parse().expect("turn")),
                item_id: Some("agent-call".parse().expect("agent id")),
            },
            "run".into(),
        )
        .await
        .expect("approval wait")
}

#[tokio::test]
async fn a_tool_wait_never_reopens_a_tool_after_replacement_or_replay() {
    use std::sync::atomic::Ordering;
    use switchboard_session_log::SessionLogEventPayload as Saved;
    enum Reset {
        Continuing,
        Replay,
        Unload,
        Replace,
    }
    for reset in [
        Reset::Continuing,
        Reset::Replay,
        Reset::Unload,
        Reset::Replace,
    ] {
        let fixture = super::ClosureFixture::new(972).await;
        fixture.rebase_and_start("turn-1").await;
        fixture
            .commit_applied(3, vec![pending_tool("p"), pending_tool("pwd")])
            .await;
        let first = fixture.read_events().await;
        assert_eq!(first.len(), 2);
        assert!(matches!(first[1].record.payload, Saved::ItemOpened { .. }));
        match reset {
            Reset::Continuing => {
                assert_eq!(
                    fixture
                        .publisher
                        .publish_rebase(fixture.stamp(4), super::running_baseline("turn-1"))
                        .await,
                    DurablePublicationOutcome::Shown
                );
            }
            Reset::Replay => {
                fixture
                    .commit_applied(4, vec![HubPublicationFact::ReplayBoundary])
                    .await
            }
            Reset::Unload => {
                fixture
                    .hub
                    .publish(
                        fixture.session.clone(),
                        session_event_model::SessionEvent::StateChanged {
                            state: session_event_model::SessionState::Unloaded,
                        },
                    )
                    .await
                    .expect("direct hub unload");
            }
            Reset::Replace => {
                fixture
                    .writer
                    .replace_history(&fixture.key, false)
                    .await
                    .expect("replace");
            }
        }
        let before = fixture.group_begun_count.load(Ordering::SeqCst);
        let wait = open_tool_wait(&fixture).await;
        let events = fixture.read_events().await;
        assert_eq!(
            fixture.group_begun_count.load(Ordering::SeqCst) - before,
            1,
            "no stale refresh was submitted"
        );
        let saved = events.last().expect("wait");
        assert_eq!(saved.event_id, wait);
        assert!(
            matches!(&saved.record.payload, Saved::ApprovalWaitOpened {private_ref,..} if private_ref=="wait")
        );
        match reset {
            Reset::Continuing => {
                assert_eq!(events.len(), 4);
                assert!(
                    matches!(&events[2].record.payload,Saved::ItemOpened{item} if item.id == first[1].record.payload.item().expect("tool").id)
                );
            }
            Reset::Replay | Reset::Unload => assert_eq!(events.len(), 3),
            Reset::Replace => {
                assert_ne!(saved.history_id, first[1].history_id);
                assert_eq!(events.len(), 1);
                assert_eq!(saved.event_number, 1);
            }
        }
    }
}

#[tokio::test]
async fn an_approval_queued_behind_a_refused_opening_survives_without_a_phantom_tool() {
    use super::super::closure::{ClosureFixture, wait_gate};
    use switchboard_session_log::SessionLogEventPayload as Saved;
    for already_open in [false, true] {
        let fixture = ClosureFixture::with_isolated_writer(973).await;
        fixture.rebase_and_start("turn-1").await;
        let mut facts = Vec::new();
        if already_open {
            fixture.commit_applied(3, vec![pending_tool("p")]).await;
        } else {
            facts.push(pending_tool("p"));
        }
        let before = fixture.read_events().await;
        facts.push(pending_tool("pwd"));
        facts.push(super::finished("never-started"));
        let (entered, release) = fixture.arm_group_begun();
        // The invalid turn end rolls back the tool in the same member savepoint.
        let batch = tokio::spawn(fixture.publisher.publish_commit(
            fixture.stamp(if already_open { 4 } else { 3 }),
            facts,
            0,
        ));
        wait_gate(entered).await;
        let wait = open_tool_wait(&fixture);
        tokio::pin!(wait);
        tokio::select! {
            biased;
            _ = &mut wait => panic!("wait completed before writer release"),
            () = std::future::ready(()) => {}
        }
        let queued = fixture.writer.queued_requests_for_test();
        release.send(()).expect("release writer");
        assert_eq!(
            queued, 1,
            "wait was enqueued while the owner still awaited confirmation"
        );
        assert_eq!(
            batch.await.expect("batch"),
            DurablePublicationOutcome::NotShown
        );
        let wait_id = wait.await;
        let events = fixture.read_events().await;
        let (wait, prefix) = events.split_last().expect("wait");
        assert_eq!(
            prefix, before,
            "failed batch must leave no description behind"
        );
        assert_eq!(wait.event_id, wait_id);
        assert!(
            matches!(&wait.record.payload,Saved::ApprovalWaitOpened{private_ref,..} if private_ref=="wait")
        );
    }
}
