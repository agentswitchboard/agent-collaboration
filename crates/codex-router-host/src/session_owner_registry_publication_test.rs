use super::*;
use crate::session_owner_publication::SessionOwnerPublisher;

use provider_session_machines::session_lifecycle_machine::CloseAttempt;
use provider_session_machines::session_owner::{PromptCompletion, PublicationStatus};
use router_clock::ClockInstant;
use session_event_model::{SessionEvent, SessionState, StopReason};
use std::time::Duration;
use switchboard_session_events::ProviderSessionEventHub;
use tokio_util::task::TaskTracker;

struct RealHubPorts {
    wire_and_store: ScenarioPorts,
    publisher: SessionOwnerPublisher,
}

impl SessionOwnerPorts for RealHubPorts {
    fn execute(
        &mut self,
        owner: OwnerAddress,
        effect: OwnerEffect,
        completions: &OwnerCompletionPort,
        caller_wakes: &mut switchboard_harness_controller::session_owner_task::OwnerCallerWakes,
    ) -> Result<Option<OwnerEvent>, OwnerTaskError> {
        match effect {
            OwnerEffect::Publish(batch) => {
                // The connection observes activation before later wire takes.
                self.wire_and_store.execute(
                    owner,
                    OwnerEffect::Publish(batch.clone()),
                    completions,
                    caller_wakes,
                )?;
                self.publisher.publish(owner, batch, completions)
            }
            OwnerEffect::Wire(SessionWireRequest::Close(run)) => {
                let rejected = self.wire_and_store.execute(
                    owner,
                    OwnerEffect::Wire(SessionWireRequest::Close(run)),
                    completions,
                    caller_wakes,
                )?;
                Ok(rejected.or(Some(OwnerEvent::Wire(SessionWireResult::Close {
                    run,
                    outcome: WireOutcome::Confirmed(()),
                }))))
            }
            effect => self
                .wire_and_store
                .execute(owner, effect, completions, caller_wakes),
        }
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_refused_closed_batch_rebases_the_real_hub_without_another_owner_command() {
    let fixture = StoreFixture::new(std::sync::Arc::new(router_clock::ManualClock::new(
        chrono::DateTime::UNIX_EPOCH,
    )))
    .await;
    let target = fixture.record_session("publication").await;
    let board_session: message_board::SessionRef =
        collaboration_protocol::ProviderIdentity::session_to_board(&target).expect("board session");
    let registry = SessionOwnerRegistry::new(
        std::sync::Arc::new(switchboard_session_store::SharedSessionStore::new(
            fixture.store.clone(),
        )),
        fixture.clock.clone(),
        NonZeroUsize::new(8).expect("mailbox"),
        NonZeroUsize::new(16).expect("completions"),
    );
    let SessionRegistration { session, launch } =
        registry.get_or_insert(target.clone(), connection());
    let (launch, lane_task) = launch.expect("owner and lane");
    let shutdown = CancellationToken::new();
    let lane_worker = tokio::spawn(lane_task.run(shutdown.clone()));

    let hub = Arc::new(ProviderSessionEventHub::new(
        fixture.clock.clone(),
        crate::provider_test_support::registration_scope(fixture.store.clone()),
    ));
    let (inbox, inbox_task) = hub.owner_inbox(board_session.clone(), NonZeroUsize::MIN);
    let address = session.owner.address;
    inbox
        .install_incarnation(None, address.incarnation.0)
        .expect("hub incarnation");
    let mut available = inbox.capacity_returned();
    let hub_worker = tokio::spawn(inbox_task.expect("new inbox").run(shutdown.clone()));
    let (transport, mut writer) = AcpTransport::new(NonZeroUsize::new(4).expect("capacity"));
    let publications = TaskTracker::new();
    let ports = RealHubPorts {
        wire_and_store: ScenarioPorts {
            lane: session.lane,
            transport: Arc::new(transport),
            target: target.clone(),
            fail_input: None,
            close_probe: None,
        },
        publisher: SessionOwnerPublisher::new(
            switchboard_session_events::DurablePublisher::for_hub_session(
                &hub,
                &board_session,
                inbox,
            ),
            fixture.clock.clone(),
            publications.clone(),
            TaskTracker::new(),
        ),
    };
    let task = tokio::spawn(launch.task.run(ports, shutdown.clone()));
    let mut snapshots = session.owner.handle.snapshots();

    let held_store = fixture.store.lock().await;
    let load = SessionOwnerCommand::Restore {
        attempt: LoadAttempt(Uuid::now_v7()),
        via: RestoreVia::Load,
    };
    session
        .owner
        .handle
        .try_submit(address, load)
        .expect("queued")
        .await
        .expect("handled")
        .expect("admitted");
    available.changed().await.expect("first rebase applied");
    drop(held_store);
    available.changed().await.expect("activation batch applied");
    assert_eq!(
        hub.live_state(&board_session).await.expect("idle"),
        SessionState::Idle
    );
    let before = hub
        .attach_loaded_live(&board_session)
        .await
        .expect("initial attachment");
    let generation = if let SessionLifecycle::Live { generation } = snapshots.borrow().lifecycle {
        generation
    } else {
        panic!("before holding publication the owner must be live");
    };

    let operation = Uuid::now_v7();
    admit_prompt(&fixture, &target, operation).await;
    let held_history = hub.hold_history_for_test(board_session.clone()).await;
    let turn = TurnId(Uuid::now_v7());
    session
        .owner
        .handle
        .try_submit(
            address,
            SessionOwnerCommand::Prompt {
                input: OwnerInput {
                    generation,
                    operation,
                    input: InputId::generate(),
                    turn,
                },
                admission: PromptAdmission::Direct,
            },
        )
        .expect("prompt queued")
        .await
        .expect("prompt handled")
        .expect("prompt admitted");
    let prompt = writer
        .recv()
        .await
        .expect("prompt taken")
        .frame
        .expect("prompt authorization");

    session
        .owner
        .handle
        .try_submit(
            address,
            SessionOwnerCommand::Close {
                generation,
                attempt: CloseAttempt(Uuid::now_v7()),
            },
        )
        .expect("close queued")
        .await
        .expect("close handled")
        .expect("close admitted");
    writer
        .recv()
        .await
        .expect("cancel taken")
        .frame
        .expect("cancel authorization");
    session
        .owner
        .handle
        .completion_port()
        .reserve(address)
        .expect("prompt completion permit")
        .send(OwnerEvent::Dispatch(DispatchResult::PromptFinished {
            authorization: prompt,
            outcome: WireOutcome::Confirmed(PromptCompletion {
                stop_reason: StopReason::EndTurn,
                local_cause: None,
                response: String::new(),
            }),
        }));
    assert!(writer.recv().await.expect("close taken").frame.is_none());
    snapshots
        .wait_for(|snapshot| {
            snapshot.projection.state == SessionState::Closed
                && matches!(snapshot.publication, PublicationStatus::Degraded { .. })
        })
        .await
        .expect("the refused terminal batch shows Degraded while the hub is unavailable");
    drop(held_history);

    let local_budget = Duration::from_secs(10);
    fixture
        .clock
        .not_due_check_now(ClockInstant::ZERO.after(local_budget))
        .await;
    fixture
        .clock
        .advance(local_budget)
        .expect("rebase deadline");
    snapshots
        .wait_for(|snapshot| snapshot.publication == PublicationStatus::Current)
        .await
        .expect("the latest applied rebase made the owner Current");
    let updated = hub
        .attach_loaded_live(&board_session)
        .await
        .expect("fresh attachment");
    assert!(updated.epoch > before.epoch);
    assert_eq!(
        hub.live_state(&board_session)
            .await
            .expect("confirmed projection"),
        SessionState::Closed
    );
    assert_eq!(
        updated.snapshot.last().map(|event| &event.event),
        Some(&SessionEvent::StateChanged {
            state: SessionState::Closed,
        })
    );
    assert!(
        !updated
            .snapshot
            .iter()
            .any(|event| matches!(event.event, SessionEvent::TurnStarted { .. })),
        "a gap requires resync to the baseline without stale turn history"
    );

    shutdown.cancel();
    task.await.expect("owner task joined").expect("clean stop");
    hub_worker.await.expect("hub task joined");
    lane_worker.await.expect("lane task joined");
    publications.close();
    publications.wait().await;
}

#[tokio::test(flavor = "current_thread")]
async fn controller_replacement_while_watcher_attached_restarts_stream_with_resync_required() {
    let setup =
        crate::session_owner_scripted_harness_test::recovery::scripted_watcher_fixture().await;
    let board_session = collaboration_protocol::ProviderIdentity::session_to_board(&setup.target)
        .expect("board target");
    let old = setup.owner();
    let old_address = old.snapshots().borrow().owner;
    let mut watcher = setup
        .hub
        .attach_loaded_live(&board_session)
        .await
        .expect("attach live watcher");
    let initial_epoch = watcher.epoch;
    let (input, caller) = setup.start_watcher_turn(&old).await;
    assert_eq!(
        caller.accepted.await.expect("old turn taken"),
        InputAcceptance::Started
    );
    loop {
        let entry = watcher
            .receiver
            .recv()
            .await
            .expect("old owner publication");
        if matches!(entry.event, SessionEvent::TurnStarted { ref input_id, ref turn_id }
            if input_id == &input.input && turn_id == &input.turn.0.to_string())
        {
            break;
        }
        assert!(!matches!(entry.event, SessionEvent::ResyncRequired { .. }));
    }
    assert_eq!(
        setup
            .hub
            .live_state(&board_session)
            .await
            .expect("old turn state"),
        SessionState::Running
    );

    let installed = setup.preparation.observe_replacement_installation();
    crate::session_owner_scripted_harness_test::recovery::force_owner_failure(
        &old,
        input.generation,
    )
    .await;
    installed
        .await
        .expect("production door installed the successor inbox");
    let successor = setup.owner();
    let successor_incarnation = successor.snapshots().borrow().owner.incarnation;
    assert_ne!(successor_incarnation, old_address.incarnation);
    assert!(
        matches!(caller.terminal.await.expect("old turn settled").reply,
        SessionOwnerReply::InputFinished { input: settled, remote: RemoteEffect::Unknown }
            if settled == input)
    );

    // The first successor command publishes its baseline. Hold the restore
    // before activation so its own history replay cannot supply this resync.
    let (preparing, release) = setup.preparation.pause_restore();
    let restore = setup.restore_settlement(&successor);
    tokio::pin!(restore);
    tokio::select! {
        reached = preparing => reached.expect("successor restore reached its preparation gate"),
        _ = &mut restore => panic!("successor restore finished before its preparation gate"),
    }
    let mut successor_snapshots = successor.snapshots();
    let rejected_baseline = successor_snapshots
        .wait_for(|snapshot| matches!(snapshot.publication, PublicationStatus::Degraded { .. }));
    tokio::pin!(rejected_baseline);
    let resync_epoch = loop {
        let publication = tokio::select! {
            event = watcher.receiver.recv() => event.expect("old watcher receives resync"),
            stalled = &mut rejected_baseline => panic!(
                "old watcher could not resync: successor baseline was refused ({:?})",
                stalled.expect("successor snapshot").publication,
            ),
        };
        match publication.event {
            SessionEvent::ResyncRequired { replay_epoch } => break replay_epoch,
            SessionEvent::StateChanged {
                state: SessionState::Unloaded | SessionState::Idle,
            } => {
                panic!("successor state arrived as continuous history");
            }
            _ => {}
        }
    };
    assert!(resync_epoch > initial_epoch);
    assert!(matches!(
        watcher.receiver.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Closed)
    ));
    let attached = setup
        .hub
        .attach_loaded_live(&board_session)
        .await
        .expect("reattach after resync");
    assert_eq!(attached.epoch, resync_epoch);
    assert_eq!(
        attached
            .snapshot
            .iter()
            .map(|entry| &entry.event)
            .collect::<Vec<_>>(),
        [&SessionEvent::StateChanged {
            state: SessionState::Unloaded
        }]
    );
    assert_eq!(
        setup
            .hub
            .live_state(&board_session)
            .await
            .expect("successor baseline"),
        SessionState::Unloaded
    );

    release.send(()).expect("release successor preparation");
    assert!(
        matches!(restore.await.reply, SessionOwnerReply::RestoreFinished(result)
        if matches!(result.disposition, provider_session_machines::session_owner::RestoreDisposition::Restored { .. }))
    );
    setup.door.shutdown().await;
}
