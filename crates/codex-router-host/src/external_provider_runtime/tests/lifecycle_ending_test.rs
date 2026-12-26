//! Read run-only retirement on the same live ACP connection and on the wire.

use super::*;
use provider_session_machines::{
    session_lifecycle_machine::{CloseOrigin, ClosePhase, SessionLifecycle},
    session_owner::{CloseOutcome, OwnerEvent, SessionOwnerCommand},
};
use tokio::sync::oneshot;

enum RetirementTrigger {
    ReaderProjectionError,
    RunLost,
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn acp_reader_projection_failure_retires_only_its_run() {
    check_run_retirement(RetirementTrigger::ReaderProjectionError).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn standalone_run_retirement_publishes_unloaded_and_sends_zero_close_frames() {
    check_run_retirement(RetirementTrigger::RunLost).await;
}

async fn check_run_retirement(trigger: RetirementTrigger) {
    let behaviours: &[&str] = match trigger {
        RetirementTrigger::ReaderProjectionError => &["advertise-close", "reader-projection-error"],
        RetirementTrigger::RunLost => &["advertise-close"],
    };
    let fixture = hub_runtime_with(behaviours).await;
    let runtime = &fixture.runtime;
    let session_id = "reactive-session-1";
    let cwd = fixture._root.path().to_owned();
    runtime
        .load_session(session_id.into(), cwd.clone())
        .await
        .expect("real initial load");
    wait_for_hub_state(&fixture, session_id, SessionState::Idle)
        .await
        .expect("published initial activation");
    let door = runtime.owner_door_slot.get().expect("real ACP owner door");
    let owner = door
        .existing_provider_session(session_id)
        .expect("registered owner");
    let mut snapshots = owner.snapshots();
    let live = snapshots.borrow().clone();
    let SessionLifecycle::Live { generation } = live.lifecycle else {
        panic!("test needs an activated run");
    };
    let mut history = fixture
        .joined
        .attach(fixture.hub_target.clone())
        .await
        .expect("attached live history");
    assert_eq!(recorded_requests(&fixture.receipt, "session/load"), 1);

    match trigger {
        RetirementTrigger::ReaderProjectionError => {
            node_test_fixture::release_fixture(&fixture.receipt, ".release-reader-error")
                .expect("release one live projection error on the wire");
        }
        RetirementTrigger::RunLost => {
            owner
                .report_event(OwnerEvent::RunLost(generation))
                .expect("admit standalone retirement");
        }
    }
    let ending = loop {
        let observed = history
            .receiver
            .recv()
            .await
            .expect("same run's hub publication");
        if let SessionEvent::StateChanged {
            state: state @ (SessionState::Unloaded | SessionState::Closed | SessionState::Archived),
        } = observed.event
        {
            break state;
        }
    };
    assert_eq!(
        ending,
        SessionState::Unloaded,
        "run retirement must not publish a confirmed close"
    );
    let retired = snapshots.wait_for(|snapshot| matches!(snapshot.lifecycle, SessionLifecycle::NotLoaded { last } if last == generation))
        .await.expect("only the original run retired");
    assert_eq!(retired.owner, live.owner);
    drop(retired);
    let retained = fixture
        .joined
        .attach(fixture.hub_target.clone())
        .await
        .expect("retained retirement");
    assert_eq!(
        retained
            .snapshot
            .iter()
            .filter(|event| matches!(
                event.event,
                SessionEvent::StateChanged {
                    state: SessionState::Unloaded
                }
            ))
            .count(),
        1
    );
    assert!(
        !runtime.retirement().is_cancelled(),
        "the provider connection must remain usable"
    );
    assert_eq!(recorded_requests(&fixture.receipt, "session/close"), 0);

    runtime
        .load_session(session_id.into(), cwd)
        .await
        .expect("same connection admits a fresh generation");
    let new = door
        .existing_provider_session(session_id)
        .expect("same owner can reopen");
    assert!(Arc::ptr_eq(&owner, &new));
    let reopened = new.snapshots().borrow().clone();
    assert_eq!(reopened.owner, live.owner);
    assert!(
        matches!(reopened.lifecycle, SessionLifecycle::Live { generation: fresh } if fresh > generation)
    );
    assert_eq!(recorded_requests(&fixture.receipt, "session/load"), 2);
    assert_eq!(recorded_requests(&fixture.receipt, "session/close"), 0);
    runtime.shutdown().await;
}

#[tokio::test]
async fn stream_lost_after_go_live_keeps_prior_success_and_settles_waiting_untaken_prompt_unsent() {
    use crate::provider_test_support::AcpFixtureScript;
    use serde_json::json;
    let session = "reactive-session-1";
    let fixture = hub_runtime_with_launch(|receipt| {
        AcpFixtureScript::new()
            .expect_request("init", "initialize", json!({"protocolVersion": 1}))
            .respond(
                "init",
                json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true}}),
            )
            .expect_recorded_request(
                "load",
                "session/load",
                json!({"sessionId":session}),
                receipt,
            )
            .respond("load", json!({}))
            .launch()
    })
    .await;
    let runtime = &fixture.runtime;
    runtime
        .load_session(session.into(), fixture._root.path().to_owned())
        .await
        .expect("caller receives successful load");
    assert_eq!(
        wait_for_hub_state(&fixture, session, SessionState::Idle).await,
        Ok(SessionState::Idle)
    );
    let owner = runtime
        .owner_door_slot
        .get()
        .expect("composed door")
        .existing_provider_session(session)
        .expect("activated owner");
    let mut snapshots = owner.snapshots();
    let live = snapshots.borrow().clone();
    let SessionLifecycle::Live { generation } = live.lifecycle else {
        panic!("successful restore is not live");
    };
    let restore = live.last_restore.expect("the prior load succeeded");
    let writer = owner
        .hold_provider_writer_capacity()
        .expect("hold the real writer capacity");
    let (dispatch, dispatched) = oneshot::channel();
    let mut pending = tokio::spawn({
        let runtime = Arc::clone(runtime);
        async move {
            runtime
                .prompt_for_operation(
                    session.into(),
                    Some(OperationId::generate()),
                    "never taken".into(),
                    Some(dispatch),
                )
                .await
        }
    });
    let approvals = runtime.client.owner_approval_bindings();
    let held = tokio::select! {
        turn = approvals.wait_for_held_turn_for_test(session) => turn,
        result = &mut pending => panic!("prompt settled before writer release: {result:?}"),
    };
    assert_eq!(runtime.held_work_approval_for_test(session), Some(held));
    assert!(
        snapshots
            .borrow()
            .queue
            .iter()
            .any(|entry| entry.input.turn == held && !entry.started)
    );
    assert!(
        !pending.is_finished(),
        "the full writer must leave the prompt waiting"
    );
    let load = std::fs::read_to_string(&fixture.receipt).expect("wire load");
    assert_eq!(load.lines().count(), 1);
    // The reader's projection failure is covered in check_run_retirement.
    // Here, inject its exact run-loss report while the writer is full.
    owner
        .report_event(OwnerEvent::RunLost(generation))
        .expect("report loss of the live stream");
    assert_eq!(
        dispatched.await.expect("dispatch observer settles"),
        ProviderPromptDispatchObservation::NotSubmitted
    );
    let result = pending.await.expect("prompt task joins");
    assert!(
        matches!(result, Err(ExternalProviderRuntimeError::TransportFailure)),
        "{result:?}"
    );
    drop(writer);
    let retired = snapshots
        .wait_for(|snapshot| snapshot.lifecycle == SessionLifecycle::NotLoaded { last: generation })
        .await
        .expect("the exact run is retired")
        .clone();
    assert_eq!(retired.owner, live.owner);
    assert_eq!(retired.last_restore, Some(restore));
    assert!(!runtime.retirement().is_cancelled());
    assert_eq!(
        wait_for_hub_state(&fixture, session, SessionState::Unloaded).await,
        Ok(SessionState::Unloaded)
    );
    runtime.shutdown().await;
    assert_eq!(
        std::fs::read_to_string(&fixture.receipt).expect("final wire traffic"),
        load
    );
}

#[cfg(unix)]
#[tokio::test]
async fn stream_lost_while_close_waits_still_releases_the_run_when_close_confirms() {
    check_inflight_close(true).await;
}

#[cfg(unix)]
#[tokio::test]
async fn connection_lost_during_inflight_close_settles_outcome_unknown_without_deadline() {
    check_inflight_close(false).await;
}

#[cfg(unix)]
async fn check_inflight_close(confirm: bool) {
    use crate::external_provider_runtime::acp_scripted_fixture::AcpFixtureScript;
    use serde_json::json;

    let session = "reactive-session-1";
    let mut gate = None;
    let fixture = hub_runtime_with_launch(|receipt| {
        let socket = receipt.with_file_name("c.sock");
        gate = Some(tokio::net::UnixListener::bind(&socket).expect("bind the taken-close gate"));
        let script = AcpFixtureScript::new()
            .expect_request("init", "initialize", json!({"protocolVersion": 1}))
            .respond("init", json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"close": {}}}}))
            .expect_request("load", "session/load", json!({"sessionId": session}))
            .respond("load", json!({}))
            .expect_recorded_request("close", "session/close", json!({"sessionId": session}), receipt)
            .wait_for_socket_signal(&socket);
        if confirm { script.respond("close", json!({})) } else { script.exit() }.launch()
    }).await;
    let runtime = &fixture.runtime;
    runtime
        .load_session(session.into(), fixture._root.path().to_owned())
        .await
        .expect("activate the restored session");
    let owner = runtime
        .owner_door_slot
        .get()
        .expect("composed door")
        .existing_provider_session(session)
        .expect("live owner");
    let snapshots = owner.snapshots();
    let SessionLifecycle::Live { generation } = snapshots.borrow().lifecycle else {
        panic!("close requires a live run");
    };
    let clock = runtime.client.runtime_clock();
    let started = clock.monotonic_now();
    let closing = tokio::spawn({
        let runtime = Arc::clone(runtime);
        async move { runtime.close_session(session.into()).await }
    });
    let (release, _) = gate
        .expect("socket listener")
        .accept()
        .await
        .expect("peer read the close");
    let inflight = snapshots.borrow().lifecycle;
    assert!(matches!(inflight, SessionLifecycle::Closing {
        generation: run,
        from: CloseOrigin::Live,
        phase: ClosePhase::Freeing,
        ..
    } if run == generation));
    assert!(!closing.is_finished());
    if confirm {
        owner
            .report_event(OwnerEvent::RunLost(generation))
            .expect("offer the stream-loss fact");
        // The owner's completion mailbox is serviced before the command mailbox.
        let _barrier = owner
            .admit(SessionOwnerCommand::AcceptSettings { generation })
            .await;
        assert_eq!(snapshots.borrow().lifecycle, inflight);
        assert!(!runtime.retirement().is_cancelled());
    }
    drop(release);
    let result = closing.await.expect("close caller settles");
    if confirm {
        result.expect("interface confirms the close after stream loss");
        assert_eq!(
            wait_for_hub_state(&fixture, session, SessionState::Unloaded).await,
            Ok(SessionState::Unloaded)
        );
    } else {
        assert!(
            matches!(result, Err(ExternalProviderRuntimeError::Operation(answer))
            if answer == CloseOutcome::OutcomeUnknown.human_phrase())
        );
        assert!(
            runtime.retirement().is_cancelled(),
            "the peer exited during the close"
        );
        assert_eq!(
            wait_for_hub_state(&fixture, session, SessionState::Unloaded).await,
            Ok(SessionState::Unloaded)
        );
    }
    assert_eq!(
        snapshots.borrow().lifecycle,
        SessionLifecycle::NotLoaded { last: generation }
    );
    assert_eq!(clock.monotonic_now(), started);
    let traffic = std::fs::read_to_string(&fixture.receipt).expect("wire close receipt");
    assert_eq!(traffic.lines().count(), 1);
    runtime.shutdown().await;
}
