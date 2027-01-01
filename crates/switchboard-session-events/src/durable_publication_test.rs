use router_clock::ClockNow as _;
use std::num::NonZeroUsize;

use message_board::SessionRef;
use router_clock::RuntimeClock;
use session_event_model::{
    InputId, SessionEvent, SessionState, SkillView, TurnLostReason, TurnOutcome,
};
use switchboard_session_log::{SessionLogEventPayload, SessionLogKey};

use tokio_util::sync::CancellationToken;
use uuid::Uuid;

use super::*;
use crate::{
    ProviderSessionEventHub, RecordingBudget,
    owner_inbox::{HubHistoryAvailability, HubPublicationBaseline, InboxAppliedState},
};

struct Fixture {
    _root: tempfile::TempDir,
    hub: Arc<ProviderSessionEventHub>,
    writer: Arc<SessionLogWriter>,
    inbox: HubSessionInbox,
    session: SessionRef,
    incarnation: Uuid,
    inbox_task: tokio::task::JoinHandle<()>,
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

    let clock: Arc<dyn RuntimeClock> =
        Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let hub = Arc::new(ProviderSessionEventHub::new(
        Arc::clone(&clock),
        Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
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
    let inbox_task = tokio::spawn(task.expect("inbox worker").run(stop.clone()));
    Fixture {
        _root: root,
        hub,
        writer,
        inbox,
        session,
        incarnation,
        inbox_task,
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
    publisher(fixture).context()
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
        active_turn_id: None,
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

async fn end_inbox_worker(fixture: &mut Fixture) {
    fixture.inbox_task.abort();
    assert!((&mut fixture.inbox_task).await.unwrap_err().is_cancelled());
    assert_eq!(
        fixture.inbox.applied_state(fixture.incarnation),
        InboxAppliedState::Closed
    );
    assert!(!fixture.writer_task.is_finished());
}

#[tokio::test(flavor = "current_thread")]
async fn save_intake_keeps_the_current_owners_record_after_the_inbox_worker_ends() {
    let mut fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    assert_eq!(
        publisher
            .publish_rebase(stamp(&fixture, 1), baseline())
            .await,
        DurablePublicationOutcome::Shown
    );
    end_inbox_worker(&mut fixture).await;

    let outcome = publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;
    assert_eq!(outcome, DurablePublicationOutcome::NotShown);
    assert!(durable_numbers(&fixture).await.is_empty());
    assert_eq!(
        saved_numbers(&fixture).await,
        1,
        "a closed inbox lost the save"
    );
    let cut = fixture
        .writer
        .durable_cut(&log_key(), 0)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cut.events.len(), 1);
    assert_eq!(
        cut.events[0].record.payload,
        SessionLogEventPayload::TurnStarted {
            turn_id: turn("turn-1")
        }
    );
    assert_eq!(publisher.saves().status(), Default::default());
    within_steps("saved without a reader", publisher.saves().settled()).await;
}

struct RefusalWarnings(tokio::sync::mpsc::UnboundedSender<(String, String)>);

impl tracing::Subscriber for RefusalWarnings {
    fn enabled(&self, metadata: &tracing::Metadata<'_>) -> bool {
        metadata.target() == "session_access" && *metadata.level() == tracing::Level::WARN
    }
    fn new_span(&self, _: &tracing::span::Attributes<'_>) -> tracing::span::Id {
        tracing::span::Id::from_u64(1)
    }
    fn record(&self, _: &tracing::span::Id, _: &tracing::span::Record<'_>) {}
    fn record_follows_from(&self, _: &tracing::span::Id, _: &tracing::span::Id) {}
    fn enter(&self, _: &tracing::span::Id) {}
    fn exit(&self, _: &tracing::span::Id) {}
    fn event(&self, event: &tracing::Event<'_>) {
        let mut message = String::new();
        let mut session = String::new();
        let mut reason = String::new();
        event.record(
            &mut |field: &tracing::field::Field, value: &dyn std::fmt::Debug| match field.name() {
                "message" => message = format!("{value:?}"),
                "session_id" => session = format!("{value:?}"),
                "reason" => reason = format!("{value:?}"),
                _ => {}
            },
        );
        if message == "session record batch refused" {
            self.0.send((session, reason)).unwrap();
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn save_intake_rejects_a_replaced_owners_first_offer_on_the_same_or_reopened_inbox() {
    for reopen in [false, true] {
        let mut fixture = fixture(8).await;
        let publisher = publisher(&fixture);
        let next = fixed_v7(4);
        let _replacement_worker = if reopen {
            end_inbox_worker(&mut fixture).await;
            let (replacement, worker) = fixture
                .hub
                .owner_inbox(fixture.session.clone(), NonZeroUsize::MIN);
            replacement.install_incarnation(None, next).unwrap();
            Some(worker.expect("fresh inbox worker"))
        } else {
            fixture
                .inbox
                .install_incarnation(Some(fixture.incarnation), next)
                .unwrap();
            None
        };
        let (sender, mut warnings) = tokio::sync::mpsc::unbounded_channel();
        let _capture = tracing::subscriber::set_default(RefusalWarnings(sender));
        let outcome = publisher
            .publish_commit(stamp(&fixture, 1), vec![started("stale")], 0)
            .await;
        assert_eq!(outcome, DurablePublicationOutcome::NotShown);
        assert_eq!(saved_numbers(&fixture).await, 0);
        let status = publisher.saves().status();
        assert_eq!((status.unsaved, status.lost), (0, 1));
        assert_eq!(
            warnings.try_recv().unwrap(),
            (
                format!("{:?}", fixture.session.session_id.as_str()),
                "\"supersededBeforeIntake\"".to_owned(),
            )
        );
        assert!(warnings.try_recv().is_err());
    }
}

#[tokio::test]
async fn a_live_batch_is_forced_then_applied_with_its_durable_number() {
    let fixture = fixture(8).await;
    let publisher = publisher(&fixture);
    assert_eq!(
        publisher
            .publish_rebase(stamp(&fixture, 1), baseline())
            .await,
        DurablePublicationOutcome::Shown
    );

    let first = publisher
        .publish_commit(stamp(&fixture, 2), vec![started("turn-1")], 0)
        .await;
    let second = publisher
        .publish_commit(stamp(&fixture, 3), vec![ended("turn-1")], 0)
        .await;

    assert_eq!(first, DurablePublicationOutcome::Shown);
    assert_eq!(second, DurablePublicationOutcome::Shown);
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

    assert_eq!(settled, DurablePublicationOutcome::Shown);
    assert_eq!(durable_numbers(&fixture).await, [1]);
    assert_eq!(saved_numbers(&fixture).await, 1, "nothing was saved again");
    assert_eq!(last_applied(&fixture), Some(2));
}

fn within_steps<T>(stage: &str, work: impl Future<Output = T>) -> impl Future<Output = T> {
    let work = Box::pin(work);
    async move {
        tokio::select! {
            biased;
            result = work => result,
            () = async {
                for _ in 0..250_000 {
                    tokio::task::yield_now().await;
                }
            } => panic!("no result within 250000 scheduler steps: {stage}"),
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn dropping_a_full_inbox_wakes_both_waiting_publishers_without_clock_advance() {
    check_full_inbox_wakeup(None).await;
}

#[tokio::test(flavor = "current_thread")]
async fn replacing_the_owner_wakes_full_inbox_publishers_still_waiting_after_five_minutes() {
    check_full_inbox_wakeup(Some(fixed_v7(4))).await;
}

async fn check_full_inbox_wakeup(replacement: Option<Uuid>) {
    within_steps("full inbox wakeup", async {
        let root = tempfile::tempdir().unwrap();
        let clock = Arc::new(router_clock::ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let writer = SessionLogWriter::open_running_for_test(
            &root
                .path()
                .join(switchboard_session_log::SESSION_LOG_FILE_NAME),
            clock.clone(),
        )
        .await
        .unwrap();
        let hub = Arc::new(
            ProviderSessionEventHub::new(
                clock.clone(),
                Arc::new(crate::registration_scope_test::StubRegistrationScopeLookup),
            )
            .with_session_log(writer),
        );
        let session: SessionRef = serde_json::from_value(serde_json::json!({
            "endpoint": {"serviceId": fixed_v7(1), "endpointId": "claude-local"},
            "sessionId": fixed_v7(2),
        }))
        .unwrap();
        let (inbox, worker) = hub.owner_inbox(session.clone(), NonZeroUsize::MIN);
        let worker = worker.expect("new inbox worker");
        let incarnation = fixed_v7(3);
        inbox.install_incarnation(None, incarnation).unwrap();
        let stamp = |sequence| HubPublicationStamp {
            incarnation,
            sequence,
        };
        let first = inbox
            .try_offer(HubPublication::Commit {
                stamp: stamp(1),
                facts: vec![],
                observed_at_seconds: 0,
            })
            .unwrap();

        // Distinct publishers have independent offer chains. Spawn them so only
        // their own wakes can resume a blocked offer.
        let mut publishers = tokio::task::JoinSet::new();
        for sequence in [2, 3] {
            let publisher = DurablePublisher::for_hub_session(&hub, &session, inbox.clone());
            let publication = publisher.publish_commit(stamp(sequence), vec![], 0);
            let (parked, waiting) = tokio::sync::oneshot::channel();
            publishers.spawn(async move {
                tokio::pin!(publication);
                assert!(futures_util::poll!(&mut publication).is_pending());
                parked.send(()).expect("report pending offer");
                publication.await
            });
            waiting.await.expect("publisher waiting on full inbox");
        }
        assert!(publishers.try_join_next().is_none());
        let expected = if let Some(new_owner) = replacement {
            let context =
                DurablePublisher::for_hub_session(&hub, &session, inbox.clone()).context();
            let offer = context.offer(HubPublication::Commit {
                stamp: stamp(4),
                facts: vec![],
                observed_at_seconds: 0,
            });
            tokio::pin!(offer);
            assert!(futures_util::poll!(&mut offer).is_pending());
            clock
                .advance(std::time::Duration::from_secs(300))
                .expect("advance");
            assert!(
                futures_util::poll!(&mut offer).is_pending(),
                "time cannot end the wait"
            );
            assert!(publishers.try_join_next().is_none());
            inbox
                .install_incarnation(Some(incarnation), new_owner)
                .expect("replace owner");
            assert!(matches!(
                offer.await,
                Err(crate::owner_inbox::HubPublicationRefusal::Superseded)
            ));
            crate::owner_inbox::HubPublicationRefusal::Superseded
        } else {
            drop(worker);
            crate::owner_inbox::HubPublicationRefusal::Closed
        };
        assert_eq!(first.await.expect("receipt"), Err(expected));
        for _ in 0..2 {
            let outcome = publishers.join_next().await.unwrap().unwrap();
            assert_eq!(outcome, DurablePublicationOutcome::NotShown);
        }
        if replacement.is_none() {
            assert_eq!(clock.monotonic_now(), router_clock::ClockInstant::ZERO);
        }
    })
    .await;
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
    assert_eq!(outcome, DurablePublicationOutcome::Shown);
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

    assert_eq!(settled, DurablePublicationOutcome::NotShown);
    assert_eq!(
        after_repair,
        [1, 2],
        "the skipped fact is shown at its original number"
    );
    assert_eq!(rebased, DurablePublicationOutcome::Shown);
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

    assert_eq!(repaired, DurablePublicationOutcome::Shown);
    assert_eq!(
        applied_before_next,
        Some(2),
        "the repair consumed no owner stamp"
    );
    assert_eq!(next, DurablePublicationOutcome::Shown);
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

    assert_eq!(gap, DurablePublicationOutcome::NotShown);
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
    assert_eq!(rebased, DurablePublicationOutcome::Shown);
    assert_eq!(ordinary, DurablePublicationOutcome::Shown);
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

    assert_eq!(settled, DurablePublicationOutcome::Shown);
    assert_eq!(durable_numbers(&fixture).await, [1]);
    assert_eq!(last_applied(&fixture), Some(2));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_superseded_incarnation_stops_publishing_and_saved_events_stay_as_they_are() {
    let fixture = closure::ClosureFixture::new(90).await;
    fixture
        .publisher
        .publish_rebase(fixture.stamp(1), baseline())
        .await;
    let (entered, release) = fixture.arm_group_begun();
    let publication =
        fixture
            .publisher
            .publish_commit(fixture.stamp(2), vec![started("turn-1")], 0);
    let in_flight = tokio::spawn(publication);
    closure::wait_gate(entered).await;
    assert_eq!(fixture.publisher.saves().status().unsaved, 1);

    // Supersede AFTER the save is already in flight: the forced save completes and stays in
    // SQLite while the inbox refuses the superseded offer; any later commit is fenced pre-save.
    fixture
        .inbox
        .install_incarnation(Some(fixture.incarnation), fixed_v7(94))
        .expect("replacement owner");
    release.send(()).expect("release in-flight save");

    assert_eq!(
        in_flight.await.expect("in-flight commit"),
        DurablePublicationOutcome::NotShown
    );
    let saved = fixture.publisher.saves().status();
    assert_eq!(
        (saved.unsaved, saved.lost),
        (0, 0),
        "the reader refusal lost no record"
    );
    assert_eq!(
        fixture.read_events().await.len(),
        1,
        "the forced save is kept"
    );
    assert!(
        fixture
            .hub
            .durable_events(&fixture.session)
            .await
            .is_empty()
    );

    // A subsequent commit from the superseded publisher is fenced before staging/saving (F5).
    let fenced = fixture
        .publisher
        .publish_commit(fixture.stamp(3), vec![ended("turn-1")], 0)
        .await;
    assert_eq!(fenced, DurablePublicationOutcome::NotShown);
    let fenced_status = fixture.publisher.saves().status();
    assert_eq!(
        (fenced_status.unsaved, fenced_status.lost),
        (0, 1),
        "the stale offer was refused and counted once"
    );
    assert_eq!(
        fixture.read_events().await.len(),
        1,
        "superseded post-fence commit must not save"
    );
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

    assert_eq!(outcome, DurablePublicationOutcome::NotShown);
    let stopped = publisher.saves().status();
    assert_eq!((stopped.unsaved, stopped.lost), (0, 1));
    assert_eq!(saved_numbers(&fixture).await, 0, "no turn start in SQLite");
    assert_eq!(last_applied(&fixture), Some(1), "zero hub emission");
    assert!(durable_numbers(&fixture).await.is_empty());
}

#[path = "durable_publication_registration_test.rs"]
mod registration;

#[path = "durable_publication_items_test.rs"]
mod items;

#[path = "durable_publication_recovery_test.rs"]
mod recovery;

#[path = "durable_publication_adoption_test.rs"]
mod adoption;

#[path = "durable_publication_coalescing_test.rs"]
mod coalescing;

#[path = "durable_publication_closure_test.rs"]
mod closure;

#[path = "durable_publication_r2_closure_test.rs"]
mod review_r2;

#[path = "durable_publication_r3_closure_test.rs"]
mod review_r3;
