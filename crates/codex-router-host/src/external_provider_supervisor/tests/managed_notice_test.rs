use super::*;

#[path = "notice_admission_test.rs"]
mod admission;
#[path = "board_notice_adapter_test.rs"]
mod board_notice_adapter;
#[cfg(debug_assertions)]
#[path = "notice_handover_fence_test.rs"]
mod handover_fence;
#[cfg(debug_assertions)]
#[path = "setting_work_interest_test.rs"]
mod setting_work_interest;
#[path = "notice_started_turn_test.rs"]
mod started_turn;
#[cfg(debug_assertions)]
#[path = "steer_work_receipt_test.rs"]
mod steer_work_receipt;
#[cfg(debug_assertions)]
#[path = "work_offer_admission_test.rs"]
mod work_offer_admission;
use crate::ManagedAcpNoticeAdapter;
use router_clock::{ManualClock, RuntimeClock};
use switchboard_message_custody::{
    handover::NoticeWriteOutcome,
    handover_notice::{
        ClaimedNotice, MachineId, ManagedNoticePort, NoticeAttemptId, NoticeAuthority,
        SessionRef as MailSessionRef,
    },
};

const NOTICE_TEXT: &str = "You have 1 new message. Read them with message_inbox.";
const HUMAN_TEXT: &str = "human prompt";

#[derive(Clone, Copy)]
enum NoticeScript {
    WakeModes,
    NoWrite,
    SettingWork,
    HoldCancelTerminal,
    #[cfg(debug_assertions)]
    OrdinarySteer(steer_work_receipt::SteerPeerAction),
    Direct,
    DirectWithLoggedOutReport,
    DirectThenSteer,
    HumanThenNoticeSteer,
    HumanEndBeforeDirectNotice,
    HumanWithQueuedPrompt,
    DirectThenProviderDeclinesSteer,
    DirectThenProviderStartsTurn,
    DirectWithSteeringAvailable,
}

include!("managed_notice_setup_test.rs");

#[path = "managed_wake_delivery_test.rs"]
mod wake_delivery;

#[tokio::test]
async fn managed_notice_provider_prompt_required_leaves_direct_delivery_for_the_next_offer() {
    use provider_session_machines::session_turn_machine::SessionTurn;

    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        clock.clone(),
        NoticeScript::DirectThenProviderDeclinesSteer,
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let authority = Arc::new(NoticeAuthority::new());
    let (adapter, recipient, initial) = prepare_notice(&rig, &clock, authority.clone());
    assert!(matches!(
        adapter
            .ready(&recipient)
            .await
            .unwrap()
            .offer(initial)
            .await,
        NoticeWriteOutcome::Written { .. }
    ));
    let exact = adapter.ready(&recipient).await.unwrap();
    assert_eq!(
        exact
            .offer(second_notice(&recipient, &clock, authority.clone()))
            .await,
        NoticeWriteOutcome::SteerNotInjected
    );
    let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
    let mut snapshots = owner.snapshots();
    snapshots
        .wait_for(|snapshot| snapshot.turn == SessionTurn::Idle)
        .await
        .unwrap();
    assert!(rig.receipt.with_extension("steer").is_file());
    assert!(!rig.receipt.with_extension("retry").exists());

    clock.advance(std::time::Duration::from_secs(60)).unwrap();
    let retry_attempt = NoticeAttemptId::mint(clock.utc_now());
    let retry = ClaimedNotice::new(
        recipient.clone(),
        retry_attempt,
        vec!["019f0000-0000-7000-8000-000000000018".parse().unwrap()],
        clock
            .monotonic_now()
            .after(std::time::Duration::from_secs(1)),
        clock.utc_now() + chrono::TimeDelta::seconds(1),
        authority,
    )
    .unwrap();
    let writer = adapter.ready(&recipient).await.unwrap();
    assert_eq!(
        writer.offer(retry).await,
        NoticeWriteOutcome::Written {
            taken_at: clock.utc_now()
        }
    );
    let retry_input = session_event_model::InputId::new(String::from(retry_attempt)).unwrap();
    snapshots
        .wait_for(|snapshot| {
            snapshot
                .last_live_turn
                .as_ref()
                .is_some_and(|turn| turn.input == retry_input)
        })
        .await
        .unwrap();
    assert!(rig.receipt.with_extension("retry").is_file());
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, true);
}

fn prepare_notice(
    rig: &SteeringSession,
    clock: &ManualClock,
    authority: Arc<NoticeAuthority>,
) -> (ManagedAcpNoticeAdapter, MailSessionRef, ClaimedNotice) {
    let machine: MachineId = "019f0000-0000-7000-8000-000000000011".parse().unwrap();
    let recipient = MailSessionRef {
        machine_id: machine.clone(),
        session_id: String::from(rig.target.session_id.clone()).parse().unwrap(),
    };
    let notice = ClaimedNotice::new(
        recipient.clone(),
        NoticeAttemptId::try_from("019f0000-0000-7000-8000-000000000015".to_owned()).unwrap(),
        vec!["019f0000-0000-7000-8000-000000000017".parse().unwrap()],
        clock
            .monotonic_now()
            .after(std::time::Duration::from_secs(1)),
        clock.utc_now() + chrono::TimeDelta::seconds(1),
        authority,
    )
    .unwrap();
    (
        ManagedAcpNoticeAdapter::new(rig.supervisor.clone(), machine),
        recipient,
        notice,
    )
}

fn second_notice(
    recipient: &MailSessionRef,
    clock: &ManualClock,
    authority: Arc<NoticeAuthority>,
) -> ClaimedNotice {
    ClaimedNotice::new(
        recipient.clone(),
        "019f0000-0000-7000-8000-000000000016"
            .to_owned()
            .try_into()
            .unwrap(),
        vec!["019f0000-0000-7000-8000-000000000018".parse().unwrap()],
        clock
            .monotonic_now()
            .after(std::time::Duration::from_secs(1)),
        clock.utc_now() + chrono::TimeDelta::seconds(1),
        authority,
    )
    .unwrap()
}

#[tokio::test]
async fn managed_claude_notice_is_written_on_take_before_the_provider_turn_ends() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        clock.clone(),
        NoticeScript::Direct,
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let (adapter, recipient, notice) =
        prepare_notice(&rig, &clock, Arc::new(NoticeAuthority::new()));

    let ready = adapter.ready(&recipient).await.unwrap();
    assert_eq!(
        ready.offer(notice).await,
        NoticeWriteOutcome::Written {
            taken_at: clock.utc_now()
        }
    );
    assert_eq!(
        rig.supervisor.owner_session_activity(&rig.target),
        crate::ProviderSessionActivity::Running
    );
    finish_notice_turn(&rig).await;
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, false);
}

#[tokio::test]
async fn idle_managed_claude_gets_notice_with_logged_out_connection_report() {
    use session_event_model::{ProviderAuthStatus, SessionState};

    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        clock.clone(),
        NoticeScript::DirectWithLoggedOutReport,
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let snapshot = rig.supervisor.owner_session_snapshot(&rig.target).unwrap();
    assert_eq!(snapshot.projection.state, SessionState::Idle);
    assert_eq!(
        snapshot.projection.capabilities.unwrap().auth_status,
        ProviderAuthStatus::LoggedOut
    );
    let (adapter, recipient, notice) =
        prepare_notice(&rig, &clock, Arc::new(NoticeAuthority::new()));

    let writer = adapter
        .ready(&recipient)
        .await
        .expect("an idle session is ready even when its connection reports LoggedOut");
    assert_eq!(
        writer.offer(notice).await,
        NoticeWriteOutcome::Written {
            taken_at: clock.utc_now()
        }
    );
    finish_notice_turn(&rig).await;
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, false);
}

#[tokio::test]
async fn notice_for_running_claude_uses_the_exact_turn_and_preserves_durable_writer_take() {
    use provider_session_machines::session_turn_machine::SessionTurn;
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        clock.clone(),
        NoticeScript::DirectThenSteer,
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let authority = Arc::new(NoticeAuthority::new());
    let (adapter, recipient, notice) = prepare_notice(&rig, &clock, authority.clone());
    let first = adapter.ready(&recipient).await.unwrap().offer(notice).await;
    assert!(matches!(first, NoticeWriteOutcome::Written { .. }));
    let snapshot = rig.supervisor.owner_session_snapshot(&rig.target).unwrap();
    assert!(matches!(snapshot.turn, SessionTurn::Running { .. }));
    let next = second_notice(&recipient, &clock, authority);
    let writer = adapter
        .ready(&recipient)
        .await
        .expect("running Claude must take the notice by steering");
    assert_eq!(
        writer.offer(next).await,
        NoticeWriteOutcome::Written {
            taken_at: clock.utc_now()
        }
    );
    assert_eq!(
        rig.supervisor
            .owner_session_snapshot(&rig.target)
            .unwrap()
            .turn,
        snapshot.turn
    );
    finish_notice_turn(&rig).await;
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, true);
}

#[tokio::test]
async fn managed_notice_running_cursor_without_steering_is_definitely_unsent_and_never_queued() {
    use switchboard_message_custody::handover::NoticePreTakeRefusal;

    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        clock.clone(),
        NoticeScript::Direct,
        collaboration_protocol::ProviderKind::Cursor,
    )
    .await;
    let authority = Arc::new(NoticeAuthority::new());
    let (adapter, recipient, first) = prepare_notice(&rig, &clock, authority.clone());
    assert!(matches!(
        adapter.ready(&recipient).await.unwrap().offer(first).await,
        NoticeWriteOutcome::Written { .. }
    ));

    let active = rig.supervisor.owner_session_snapshot(&rig.target).unwrap();
    let second = second_notice(&recipient, &clock, authority);
    assert_eq!(
        adapter.ready(&recipient).await.unwrap().offer(second).await,
        NoticeWriteOutcome::DefinitelyNotWritten(NoticePreTakeRefusal::CannotSteer)
    );
    let snapshot = rig.supervisor.owner_session_snapshot(&rig.target).unwrap();
    assert_eq!(snapshot.turn, active.turn);
    assert_eq!(snapshot.queue, active.queue);
    finish_notice_turn(&rig).await;
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, false);
}

#[tokio::test]
async fn retired_custody_cannot_take_a_managed_claude_notice() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        clock.clone(),
        NoticeScript::NoWrite,
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let authority = Arc::new(NoticeAuthority::new());
    let (adapter, recipient, notice) = prepare_notice(&rig, &clock, authority.clone());
    let ready = adapter.ready(&recipient).await.unwrap();
    authority.close();

    assert!(matches!(
        ready.offer(notice).await,
        NoticeWriteOutcome::DefinitelyNotWritten(_)
    ));
    assert_eq!(
        rig.supervisor.owner_session_activity(&rig.target),
        crate::ProviderSessionActivity::Idle
    );
    rig.supervisor.shutdown().await.unwrap();
}

async fn finish_notice_turn(rig: &SteeringSession) {
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle, session_turn_machine::SessionTurn,
    };
    let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
    let mut snapshots = owner.snapshots();
    let snapshot = snapshots.borrow().clone();
    let (SessionLifecycle::Live { generation }, SessionTurn::Running { turn }) =
        (snapshot.lifecycle, snapshot.turn)
    else {
        panic!("expected a live foreground turn");
    };
    owner.cancel_turn(generation, turn).await.unwrap().unwrap();
    snapshots
        .wait_for(|state| state.turn == SessionTurn::Idle)
        .await
        .unwrap();
}

#[tokio::test]
async fn peer_cancel_does_not_end_the_turn_until_its_separate_terminal_fact() {
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle, session_owner::CancelDrainReport,
        session_turn_machine::SessionTurn,
    };
    use session_event_model::{StopReason, TurnOutcome};

    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        Arc::clone(&clock),
        NoticeScript::HoldCancelTerminal,
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let terminal = tokio::net::UnixListener::bind(rig.receipt.with_extension("cancel.sock"))
        .expect("peer terminal release socket");
    let (adapter, recipient, notice) =
        prepare_notice(&rig, &clock, Arc::new(NoticeAuthority::new()));
    assert!(matches!(
        adapter
            .ready(&recipient)
            .await
            .expect("ready")
            .offer(notice)
            .await,
        NoticeWriteOutcome::Written { .. }
    ));
    let owner = rig
        .supervisor
        .session_owner_for(&rig.target)
        .expect("active owner");
    let mut snapshots = owner.snapshots();
    let running = snapshots.borrow().clone();
    let (SessionLifecycle::Live { generation }, SessionTurn::Running { turn }) =
        (running.lifecycle, running.turn)
    else {
        panic!("foreground was not running");
    };

    assert_eq!(
        owner
            .cancel_turn(generation, turn)
            .await
            .expect("cancel dispatched")
            .expect("cancel receipt"),
        CancelDrainReport::Drained
    );
    let (peer, _) = terminal.accept().await.expect("peer saw session/cancel");
    assert_eq!(snapshots.borrow().turn, SessionTurn::Cancelling { turn });
    assert!(snapshots.borrow().last_live_turn.is_none());
    drop(peer);

    let ended = snapshots
        .wait_for(|snapshot| snapshot.turn == SessionTurn::Idle)
        .await
        .expect("peer terminal fact reduced");
    assert!(matches!(
        ended.last_live_turn.as_ref(),
        Some(observed)
            if observed.turn == turn
                && matches!(observed.outcome, TurnOutcome::Ended { stop_reason: StopReason::Cancelled, .. })
    ));
    drop(ended);
    rig.supervisor.shutdown().await.expect("fixture shutdown");
    assert_wire_script_completed(&rig, false);
}

fn assert_wire_script_completed(rig: &SteeringSession, expects_steer: bool) {
    assert!(rig.receipt.with_extension("prompt").is_file());
    assert_eq!(rig.receipt.with_extension("steer").is_file(), expects_steer);
    assert!(
        !rig.receipt.exists(),
        "unexpected wire traffic: {:?}",
        std::fs::read_to_string(&rig.receipt)
    );
}

#[tokio::test]
async fn managed_notice_cannot_replace_a_captured_turn_that_ends_before_take() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        clock.clone(),
        NoticeScript::DirectWithSteeringAvailable,
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let authority = Arc::new(NoticeAuthority::new());
    let (adapter, recipient, initial) = prepare_notice(&rig, &clock, authority.clone());
    assert!(matches!(
        adapter
            .ready(&recipient)
            .await
            .unwrap()
            .offer(initial)
            .await,
        NoticeWriteOutcome::Written { .. }
    ));
    let captured = adapter.ready(&recipient).await.unwrap();
    finish_notice_turn(&rig).await;

    let outcome = captured
        .offer(second_notice(&recipient, &clock, authority))
        .await;
    assert!(matches!(
        outcome,
        NoticeWriteOutcome::DefinitelyNotWritten(_)
    ));
    assert_eq!(
        rig.supervisor.owner_session_activity(&rig.target),
        crate::ProviderSessionActivity::Idle
    );
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, false);
}

#[tokio::test]
async fn managed_notice_steer_respects_the_retired_custody_fence() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let rig = managed_notice_fixture(
        clock.clone(),
        NoticeScript::DirectWithSteeringAvailable,
        collaboration_protocol::ProviderKind::ClaudeCode,
    )
    .await;
    let (adapter, recipient, initial) =
        prepare_notice(&rig, &clock, Arc::new(NoticeAuthority::new()));
    assert!(matches!(
        adapter
            .ready(&recipient)
            .await
            .unwrap()
            .offer(initial)
            .await,
        NoticeWriteOutcome::Written { .. }
    ));
    let captured = adapter.ready(&recipient).await.unwrap();
    let retired = Arc::new(NoticeAuthority::new());
    let notice = second_notice(&recipient, &clock, retired.clone());
    retired.close();

    assert!(matches!(
        captured.offer(notice).await,
        NoticeWriteOutcome::DefinitelyNotWritten(_)
    ));
    finish_notice_turn(&rig).await;
    rig.supervisor.shutdown().await.unwrap();
    assert_wire_script_completed(&rig, false);
}
