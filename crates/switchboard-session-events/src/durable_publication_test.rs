use std::num::NonZeroUsize;

use message_board::SessionRef;
use session_event_model::{
    InputId, SessionEvent, SessionState, SkillView, TurnLostReason, TurnOutcome,
};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey};
use switchboard_session_store::ProviderOperationStore;
use tokio_util::sync::CancellationToken;

use super::*;
use crate::{
    ProviderSessionEventHub, RecordingBudget,
    owner_inbox::{HubHistoryAvailability, HubPublicationBaseline},
};

struct Fixture {
    _root: tempfile::TempDir,
    hub: Arc<ProviderSessionEventHub>,
    writer: Arc<SessionLogWriter>,
    inbox: HubSessionInbox,
    session: SessionRef,
    incarnation: Uuid,
    writer_task: tokio::task::JoinHandle<()>,
    writer_stop: CancellationToken,
    _stop: tokio_util::sync::DropGuard,
}

/// A fixed UUIDv7 for fixture ids, never read from the wall clock.
fn fixed_v7(seconds: u64) -> Uuid {
    Uuid::new_v7(uuid::Timestamp::from_unix(
        uuid::NoContext,
        1_765_000_000 + seconds,
        0,
    ))
}

async fn fixture(capacity: usize) -> Fixture {
    let root = tempfile::tempdir().expect("temporary store");
    let store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
        .await
        .expect("operations store");
    let clock: Arc<dyn RuntimeClock> =
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let hub = Arc::new(ProviderSessionEventHub::new(
        Arc::new(tokio::sync::Mutex::new(store)),
        Arc::clone(&clock),
    ));
    let (writer, writer_task) = SessionLogWriter::open(
        &root
            .path()
            .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
        clock,
        RecordingBudget::default(),
    )
    .await
    .expect("session log");
    writer.run_startup_recovery().await.expect("startup repair");
    let stop = CancellationToken::new();
    let writer_stop = stop.child_token();
    let writer_task = tokio::spawn(writer_task.run(writer_stop.clone()));
    let session: SessionRef = serde_json::from_value(serde_json::json!({
        "endpoint": {"serviceId": fixed_v7(1), "endpointId": "claude-local"},
        "sessionId": fixed_v7(2),
    }))
    .expect("session");
    let (inbox, task) = hub.owner_inbox(
        session.clone(),
        NonZeroUsize::new(capacity).expect("capacity"),
    );
    let incarnation = fixed_v7(3);
    inbox
        .install_incarnation(None, incarnation)
        .expect("install owner");
    tokio::spawn(task.expect("inbox worker").run(stop.clone()));
    Fixture {
        _root: root,
        hub,
        writer,
        inbox,
        session,
        incarnation,
        writer_task,
        writer_stop,
        _stop: stop.drop_guard(),
    }
}

fn log_key() -> SessionLogKey {
    SessionLogKey::new("session-under-test")
}

fn publisher(fixture: &Fixture) -> DurablePublisher {
    DurablePublisher::new(
        fixture.inbox.clone(),
        Some(Arc::clone(&fixture.writer)),
        SessionLogSessionInput {
            session_key: log_key(),
            agent_kind: Some("claude".to_owned()),
            agent_session_id: None,
        },
        RegistrationLookup::new(Arc::downgrade(&fixture.hub), fixture.session.clone()),
    )
}

fn context(fixture: &Fixture) -> PublishContext {
    PublishContext {
        inbox: fixture.inbox.clone(),
        writer: Some(Arc::clone(&fixture.writer)),
        session: log_key(),
    }
}

fn stamp(fixture: &Fixture, sequence: u64) -> HubPublicationStamp {
    HubPublicationStamp {
        incarnation: fixture.incarnation,
        sequence,
    }
}

fn baseline() -> HubPublicationBaseline {
    HubPublicationBaseline {
        state: SessionState::Idle,
        turn_running: false,
        capabilities: None,
        settings: None,
        skills: SkillView::Unknown,
        history: HubHistoryAvailability::Available,
    }
}

fn started(turn: &str) -> HubPublicationFact {
    HubPublicationFact::Event(SessionEvent::TurnStarted {
        turn_id: turn.to_owned(),
        input_id: InputId::new("input").expect("input id"),
    })
}

fn ended(turn: &str) -> HubPublicationFact {
    HubPublicationFact::Event(SessionEvent::TurnEnded {
        turn_id: turn.to_owned(),
        outcome: TurnOutcome::Lost {
            reason: TurnLostReason::EndNotObservable,
        },
    })
}

async fn durable_numbers(fixture: &Fixture) -> Vec<u64> {
    fixture
        .hub
        .durable_events(&fixture.session)
        .await
        .iter()
        .map(|event| event.event_number)
        .collect()
}

async fn saved_numbers(fixture: &Fixture) -> u64 {
    fixture
        .writer
        .head(&log_key())
        .await
        .expect("head")
        .map_or(0, |head| head.newest_event_number)
}

fn last_applied(fixture: &Fixture) -> Option<u64> {
    match fixture.inbox.applied_state(fixture.incarnation) {
        InboxAppliedState::Live {
            last_applied_stamp, ..
        } => last_applied_stamp,
        other => panic!("inbox not live: {other:?}"),
    }
}

/// Saves a batch's facts to the log without offering it, as if its hub offer was lost.
async fn save_without_offer(
    fixture: &Fixture,
    payloads: Vec<SessionLogEventPayload>,
) -> SessionLogCommitted {
    let events = payloads
        .into_iter()
        .map(|payload| fixture.writer.new_event(payload))
        .collect();
    fixture
        .writer
        .commit_events(
            log_key(),
            Some(SessionLogSessionInput {
                session_key: log_key(),
                agent_kind: None,
                agent_session_id: None,
            }),
            events,
        )
        .await
        .expect("saved")
}

fn turn(id: &str) -> switchboard_session_payloads::TurnId {
    id.parse().expect("turn id")
}

#[tokio::test]
async fn a_live_batch_is_forced_then_applied_with_its_durable_number() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    assert_eq!(
        publisher
            .publish_rebase(stamp(&fixture, 1), baseline())
            .await,
        DurablePublicationOutcome::Applied
    );

    let first = publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;
    let second = publisher
        .publish_commit(stamp(&fixture, 3), vec![ended("turn-1")], 0)
        .await;

    assert_eq!(first, DurablePublicationOutcome::Applied);
    assert_eq!(second, DurablePublicationOutcome::Applied);
    assert_eq!(durable_numbers(&fixture).await, [1, 2]);
    assert_eq!(saved_numbers(&fixture).await, 2);
}

#[tokio::test]
async fn an_applied_batch_whose_receipt_was_lost_settles_without_a_rewrite_or_a_second_publish() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;
    let head = fixture
        .writer
        .head(&log_key())
        .await
        .expect("head")
        .expect("log");

    let settled = context(&fixture)
        .reconcile(stamp(&fixture, 2), Some((head.history_id, 1)))
        .await;

    assert_eq!(settled, DurablePublicationOutcome::Applied);
    assert_eq!(durable_numbers(&fixture).await, [1]);
    assert_eq!(saved_numbers(&fixture).await, 1, "nothing was saved again");
    assert_eq!(last_applied(&fixture), Some(2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_batch_refused_by_a_full_inbox_waits_for_room_and_offers_the_same_batch_again() {
    let fixture = fixture(1).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    let held = fixture
        .hub
        .hold_history_for_test(fixture.session.clone())
        .await;
    let filler = fixture
        .inbox
        .try_offer(HubPublication::Commit {
            stamp: stamp(&fixture, 2),
            facts: Vec::new(),
            observed_at_seconds: 0,
        })
        .expect("the one slot");

    let waiting =
        tokio::spawn(publisher.publish_commit(stamp(&fixture, 3), vec![started("turn-1")], 0));
    tokio::task::yield_now().await;
    drop(held);
    let outcome = waiting.await.expect("publisher");

    assert!(matches!(filler.await, Ok(Ok(_))));
    assert_eq!(outcome, DurablePublicationOutcome::Applied);
    assert_eq!(durable_numbers(&fixture).await, [1]);
}

#[tokio::test]
async fn a_skipped_batch_is_never_applied_without_its_durable_fact_and_a_later_rebase_restores_it()
{
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;
    // Batch 3 was saved and its hub offer lost.
    let skipped = save_without_offer(
        &fixture,
        vec![SessionLogEventPayload::TurnEnded {
            turn_id: turn("turn-1"),
            outcome: switchboard_session_log::TurnEndOutcome::Lost,
        }],
    )
    .await;

    let settled = context(&fixture)
        .reconcile(stamp(&fixture, 3), Some((skipped.history_id.clone(), 2)))
        .await;
    let after_repair = durable_numbers(&fixture).await;
    let rebased = publisher
        .publish_rebase(stamp(&fixture, 4), baseline())
        .await;

    assert_eq!(settled, DurablePublicationOutcome::Refused);
    assert_eq!(
        after_repair,
        [1, 2],
        "the skipped fact is shown at its original number"
    );
    assert_eq!(rebased, DurablePublicationOutcome::Applied);
    assert_eq!(durable_numbers(&fixture).await, [1, 2]);
    let events = fixture.hub.durable_events(&fixture.session).await;
    assert_eq!(
        events.last().map(|event| event.event_id.clone()),
        skipped.events.last().map(|event| event.event_id.clone())
    );
}

#[tokio::test]
async fn a_stamp_neutral_repair_leaves_the_next_owner_batch_to_apply_on_its_first_offer() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    let saved = save_without_offer(
        &fixture,
        vec![SessionLogEventPayload::TurnStarted {
            turn_id: turn("turn-1"),
        }],
    )
    .await;
    // Batch 2's stamp applied, but its durable events did not reach the inbox.
    fixture
        .inbox
        .try_offer(HubPublication::Commit {
            stamp: stamp(&fixture, 2),
            facts: vec![started("turn-1")],
            observed_at_seconds: 0,
        })
        .expect("offer")
        .await
        .expect("worker")
        .expect("applied");

    let repaired = context(&fixture)
        .reconcile(stamp(&fixture, 2), Some((saved.history_id, 1)))
        .await;
    let applied_before_next = last_applied(&fixture);
    let next = publisher
        .publish_commit(stamp(&fixture, 3), vec![ended("turn-1")], 0)
        .await;

    assert_eq!(repaired, DurablePublicationOutcome::Applied);
    assert_eq!(
        applied_before_next,
        Some(2),
        "the repair consumed no owner stamp"
    );
    assert_eq!(next, DurablePublicationOutcome::Applied);
    assert_eq!(durable_numbers(&fixture).await, [1, 2]);
}

#[tokio::test]
async fn a_stamp_gap_installs_the_committed_cut_and_leaves_the_rest_to_the_owner_rebase() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;
    // Batch 3 was saved, never offered; batch 4 then arrives out of sequence.
    save_without_offer(
        &fixture,
        vec![SessionLogEventPayload::TurnEnded {
            turn_id: turn("turn-1"),
            outcome: switchboard_session_log::TurnEndOutcome::Lost,
        }],
    )
    .await;

    let gap = publisher
        .publish_commit(stamp(&fixture, 4), vec![started("turn-2")], 0)
        .await;
    let numbers_after_gap = durable_numbers(&fixture).await;
    let stamp_after_gap = last_applied(&fixture);
    let rebased = publisher
        .publish_rebase(stamp(&fixture, 5), baseline())
        .await;
    let ordinary = publisher
        .publish_commit(stamp(&fixture, 6), vec![ended("turn-2")], 0)
        .await;

    assert_eq!(gap, DurablePublicationOutcome::Refused);
    assert_eq!(
        numbers_after_gap,
        [1, 2, 3],
        "batch 4's fact is shown without new traffic"
    );
    assert_eq!(
        stamp_after_gap,
        Some(2),
        "the owner's pending rebase is not cancelled"
    );
    assert_eq!(rebased, DurablePublicationOutcome::Applied);
    assert_eq!(ordinary, DurablePublicationOutcome::Applied);
    assert_eq!(durable_numbers(&fixture).await, [1, 2, 3, 4]);
}

#[tokio::test]
async fn a_batch_whose_events_a_repair_already_installed_applies_without_showing_them_twice() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    let saved = save_without_offer(
        &fixture,
        vec![SessionLogEventPayload::TurnStarted {
            turn_id: turn("turn-1"),
        }],
    )
    .await;
    context(&fixture)
        .repair_durable_cut(fixture.incarnation)
        .await;
    let cut = fixture
        .writer
        .durable_cut(&log_key(), 0)
        .await
        .expect("cut")
        .expect("log");
    let mut facts = vec![started("turn-1")];
    facts.extend(
        cut.events
            .into_iter()
            .map(|event| HubPublicationFact::Durable(Box::new(event))),
    );

    fixture
        .inbox
        .try_offer(HubPublication::Commit {
            stamp: stamp(&fixture, 2),
            facts,
            observed_at_seconds: 0,
        })
        .expect("offer")
        .await
        .expect("worker")
        .expect("applied");
    let settled = context(&fixture)
        .reconcile(stamp(&fixture, 2), Some((saved.history_id, 1)))
        .await;

    assert_eq!(settled, DurablePublicationOutcome::Applied);
    assert_eq!(durable_numbers(&fixture).await, [1]);
    assert_eq!(last_applied(&fixture), Some(2));
}

#[tokio::test]
async fn a_superseded_incarnation_stops_publishing_and_saved_events_stay_as_they_are() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    fixture
        .inbox
        .install_incarnation(Some(fixture.incarnation), fixed_v7(4))
        .expect("replacement owner");

    let outcome = publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;

    assert_eq!(outcome, DurablePublicationOutcome::Refused);
    assert_eq!(saved_numbers(&fixture).await, 1, "the forced save is kept");
    assert!(durable_numbers(&fixture).await.is_empty());
}

#[tokio::test]
async fn a_batch_the_log_could_not_save_reaches_no_reader() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    fixture.writer_stop.cancel();
    let Fixture { writer_task, .. } = &fixture;
    while !writer_task.is_finished() {
        tokio::task::yield_now().await;
    }

    let outcome = publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;

    assert_eq!(outcome, DurablePublicationOutcome::Refused);
    assert_eq!(last_applied(&fixture), Some(1), "zero hub emission");
    assert!(durable_numbers(&fixture).await.is_empty());
}

/// Every event a subscriber has been sent so far, without waiting.
fn emitted(
    receiver: &mut tokio::sync::broadcast::Receiver<collaboration_contracts::HubEvent>,
) -> Vec<SessionEvent> {
    let mut events = Vec::new();
    while let Ok(event) = receiver.try_recv() {
        events.push(event.event);
    }
    events
}

#[tokio::test]
async fn facts_the_log_refuses_by_its_own_rules_reach_no_reader_and_are_never_applied() {
    use collaboration_contracts::SessionEventHub as _;
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    publisher
        .publish_rebase(stamp(&fixture, 1), baseline())
        .await;
    let mut subscriber = fixture
        .hub
        .attach(fixture.session.clone())
        .await
        .expect("attach")
        .receiver;

    // A turn that never started in the log cannot end in it; the hub alone would take it.
    let outcome = publisher
        .publish_commit(stamp(&fixture, 2), vec![ended("never-started")], 0)
        .await;
    let emitted_after_refusal = emitted(&mut subscriber);
    let stamp_after_refusal = last_applied(&fixture);
    // Control: once the owner rebases (which asks subscribers to attach again), a batch the log
    // accepts reaches a subscriber attached the same way.
    let rebased = publisher
        .publish_rebase(stamp(&fixture, 3), baseline())
        .await;
    let mut subscriber = fixture
        .hub
        .attach(fixture.session.clone())
        .await
        .expect("attach again")
        .receiver;
    let accepted = publisher
        .publish_commit(stamp(&fixture, 4), vec![started("turn-1")], 0)
        .await;
    let emitted_after_accepted = emitted(&mut subscriber);

    assert_eq!(
        outcome,
        DurablePublicationOutcome::LogRefused(
            switchboard_session_log::SessionLogEventRefusal::TurnNotOpen
        )
    );
    assert!(
        emitted_after_refusal.is_empty(),
        "no lasting fact of the refused batch reached a subscriber: {emitted_after_refusal:?}"
    );
    assert_eq!(
        stamp_after_refusal,
        Some(1),
        "the refused batch's stamp never applied"
    );
    assert_eq!(rebased, DurablePublicationOutcome::Applied);
    assert_eq!(accepted, DurablePublicationOutcome::Applied);
    assert!(
        emitted_after_accepted
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnStarted { turn_id, .. } if turn_id == "turn-1")),
        "the subscriber does receive a batch the log accepts: {emitted_after_accepted:?}"
    );
    assert!(
        !emitted_after_accepted
            .iter()
            .any(|event| matches!(event, SessionEvent::TurnEnded { .. })),
        "the refused end never appears later either: {emitted_after_accepted:?}"
    );
    assert_eq!(
        saved_numbers(&fixture).await,
        1,
        "only the accepted start was saved"
    );
    assert_eq!(durable_numbers(&fixture).await, [1]);
}

#[path = "durable_publication_registration_test.rs"]
mod registration;
