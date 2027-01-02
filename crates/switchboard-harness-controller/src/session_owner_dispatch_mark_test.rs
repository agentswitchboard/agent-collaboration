use super::*;
use crate::binding_dispatch_permit::{BindingUncertainty, LiveDispatchConflict};
use crate::session_owner_task::SessionOwnerTask;
use provider_session_machines::{
    SessionGeneration,
    session_lifecycle_machine::SessionLifecycle,
    session_owner::{ConnectionEpoch, LastLiveTurn, OwnerIncarnation},
    session_turn_machine::TurnId,
};
use router_clock::ManualClock;
use session_event_model::{InputId, StopReason, TurnOutcome};
use std::sync::{Arc, Mutex, OnceLock};
use switchboard_session_store::{SharedSessionStore, store_fixture::StoreFixture};
use tokio_util::task::TaskTracker;
use uuid::Uuid;

#[tokio::test]
async fn queued_offer_and_recheck_name_only_the_current_runs_ended_operation() {
    let id = |n: u128| Uuid::from_u128(0x019abcde_f001_7a23_8b45_000000000000 + n);
    let owner = OwnerAddress {
        incarnation: OwnerIncarnation(id(1)),
        connection_epoch: ConnectionEpoch(id(2)),
    };
    let generation = SessionGeneration::from_number(1);
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let (_task, handle) = SessionOwnerTask::new(owner, clock.clone());
    let mut snapshot = handle.snapshots().borrow().clone();
    snapshot.lifecycle = SessionLifecycle::Live { generation };
    snapshot.last_live_turn = Some(LastLiveTurn {
        operation: id(3),
        generation,
        turn: TurnId(id(4)),
        input: InputId::generate(),
        outcome: TurnOutcome::Ended {
            stop_reason: StopReason::EndTurn,
            local_cause: None,
        },
        cancel_requested: false,
        observed_at_ms: 0,
    });
    let (published, snapshots) = watch::channel(snapshot);
    let fixture = StoreFixture::new(clock.clone()).await;
    let target = fixture.record_session("queued").await;
    let binding = Arc::new(BindingUncertainty::default());
    assert!(binding.outcomes.set(Mutex::default()).is_ok());
    let (checked, mut checks) = tokio::sync::mpsc::unbounded_channel();
    binding.live_dispatch_blocker.get_or_init(|| {
        Arc::new(move |_, _, ended| {
            checked.send(ended).unwrap();
            ended.map(|operation| LiveDispatchConflict {
                operation: operation_id(operation).unwrap(),
                is_close: false,
                wait_for_eligibility: true,
            })
        })
    });
    let (lane, _runner) = SessionStoreLane::with_binding(
        owner.incarnation,
        target,
        Arc::new(SharedSessionStore::new(fixture.store.clone())),
        clock,
        Arc::new(OnceLock::from(binding.clone())),
    );
    let tasks = TaskTracker::new();
    let storage = SessionOwnerStorage::new(lane, tasks.clone(), snapshots);
    let queued = OwnerInput {
        operation: id(5),
        generation,
        turn: TurnId(id(6)),
        input: InputId::generate(),
    };

    let offer = storage
        .report_dispatch(
            owner,
            queued,
            LaneDispatchKind::QueuedPrompt,
            None,
            &handle.completion_port(),
        )
        .unwrap();
    assert!(matches!(
        offer,
        Some(OwnerEvent::Store(
            SessionStoreResult::QueuedDispatchBusy { .. }
        ))
    ));
    assert_eq!(checks.try_recv().unwrap(), Some(id(3)));
    assert_eq!(checks.recv().await.unwrap(), Some(id(3)));

    published.send_modify(|snapshot| {
        snapshot.lifecycle = SessionLifecycle::Live {
            generation: SessionGeneration::from_number(2),
        };
    });
    binding.eligibility_changed();
    assert_eq!(checks.recv().await.unwrap(), None);
    tasks.close();
    tasks.wait().await;
}
