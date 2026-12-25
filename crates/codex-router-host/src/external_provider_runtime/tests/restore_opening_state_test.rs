//! Run-only cleanup and held-restore guidance on the actual ACP binding.

#[path = "opening_close_race_test.rs"]
mod close_race;
#[path = "opening_binding_model_test.rs"]
mod model;
#[path = "opening_reader_endings_test.rs"]
mod reader_endings;
#[path = "opening_reader_retirement_test.rs"]
mod reader_retirement;
#[path = "opening_readmission_test.rs"]
mod readmission;
#[path = "opening_reply_custody_test.rs"]
mod reply_custody;
#[path = "restore_setter_claim_test.rs"]
mod setter_claim;
#[path = "opening_taken_reply_test.rs"]
#[cfg(unix)]
mod taken_reply;
#[path = "opening_writer_lifetime_test.rs"]
mod writer_lifetime;

use super::*;
use provider_session_machines::{
    harness_lifecycle::{CloseFact, HeldOpeningKind, LifecycleRefusal},
    session_lifecycle_machine::CloseAttempt,
    session_owner::WriterState,
};
use std::sync::Mutex;

fn restore_request(
    fixture: &HubRuntime,
    owner: OwnerAddress,
    run: RunAttempt<LoadAttempt>,
) -> OpenRequest {
    OpenRequest::Restore {
        owner,
        run,
        session: HarnessSessionId("reactive-session-1".into()),
        via: RestoreVia::Load,
        setup: OpenSetup {
            cwd: fixture._root.path().to_owned(),
            work_roots: Default::default(),
            scratch_folder: None,
            mcp_session_auth: None,
        },
        requested_mode: None,
        requested_model: None,
        requested_effort: None,
    }
}

#[tokio::test]
async fn a_pending_restore_waits_and_a_held_restore_needs_its_owner_to_continue() {
    let fixture = hub_runtime().await;
    let tasks = TaskTracker::new();
    let (owner, mut binding) = bind_fixture(&fixture.runtime, &tasks);
    let run = RunAttempt {
        generation: SessionGeneration::from_number(1),
        attempt: LoadAttempt(Uuid::now_v7()),
    };
    let stop = CancellationToken::new();
    let (reply, mut answer) = oneshot::channel();
    binding
        .open(
            restore_request(&fixture, owner, run),
            Box::new(Reply(reply)),
            Arc::new(AcceptEvents),
            Box::pin(stop.clone().cancelled_owned()),
        )
        .expect("open on the live writer");
    let (duplicate, _no_answer) = oneshot::channel();
    let pending = binding
        .open(
            restore_request(&fixture, owner, run),
            Box::new(Reply(duplicate)),
            Arc::new(AcceptEvents),
            Box::pin(stop.clone().cancelled_owned()),
        )
        .expect_err("the original load owns the pending opening");
    assert_eq!(pending, LifecycleRefusal::OpeningInProgress);
    assert_eq!(pending.valid_moves(), &[LifecycleMove::WaitForOpening]);
    assert!(matches!(
        answer.try_recv(),
        Err(oneshot::error::TryRecvError::Empty)
    ));
    let OpeningFact::Restored {
        run: exact,
        opening: RestoredOpening::Loaded { readback, .. },
    } = answer.await.expect("waiting yields the original load")
    else {
        panic!("the existing restore did not load");
    };
    assert_eq!(exact, run);
    let (duplicate, _no_answer) = oneshot::channel();
    let held = binding
        .open(
            restore_request(&fixture, owner, run),
            Box::new(Reply(duplicate)),
            Arc::new(AcceptEvents),
            Box::pin(stop.clone().cancelled_owned()),
        )
        .expect_err("the loaded result is already held");
    assert_eq!(
        held,
        LifecycleRefusal::OpeningAlreadyHeld(HeldOpeningKind::Restore),
        "a held restore must continue its setup, not wait for a second opening reply"
    );
    assert_eq!(held.valid_moves(), &[LifecycleMove::ContinueHeldOpening]);
    let load_with_wrong_session = OpenRequest::Restore {
        owner,
        run,
        session: HarnessSessionId("other-session".into()),
        via: RestoreVia::Load,
        setup: OpenSetup {
            cwd: fixture._root.path().to_owned(),
            work_roots: Default::default(),
            scratch_folder: None,
            mcp_session_auth: None,
        },
        requested_mode: None,
        requested_model: None,
        requested_effort: None,
    };
    let (wrong, _no_wrong_answer) = oneshot::channel();
    let mismatch = binding
        .open(
            load_with_wrong_session,
            Box::new(Reply(wrong)),
            Arc::new(AcceptEvents),
            Box::pin(stop.clone().cancelled_owned()),
        )
        .expect_err("same generation and attempt do not excuse the wrong session ID");
    assert_eq!(mismatch, LifecycleRefusal::AttemptMismatch);
    assert_eq!(
        mismatch.valid_moves(),
        &[LifecycleMove::CorrectRequest],
        "wrong-session guidance must never offer to continue another session's setup"
    );
    let accepted = AcceptedRunSettings {
        catalogue: readback.catalogue,
        router_auto_requested: readback.router_auto_requested,
    };
    binding
        .accept_settings(OpenAttempt::Restore(run), &accepted)
        .expect("continue the held restore's exact setup");
    binding
        .activate(
            ActivationSetup::Restored(run),
            accepted.clone(),
            Arc::new(AcceptEvents),
            Box::pin(stop.clone().cancelled_owned()),
        )
        .expect("activate the original restore");
    let duplicate = binding
        .activate(
            ActivationSetup::Restored(run),
            accepted,
            Arc::new(AcceptEvents),
            Box::pin(stop.clone().cancelled_owned()),
        )
        .expect_err("the existing reader is already active");
    assert_eq!(
        duplicate,
        ActivationRefusal::AlreadyActive,
        "opening guidance must retain the call-specific duplicate-active fact"
    );
    assert_eq!(
        duplicate.valid_moves(),
        &[LifecycleMove::KeepActiveRun, LifecycleMove::Retire]
    );
    assert_eq!(recorded_requests(&fixture.receipt, "session/load"), 1);
    binding.retire(run.generation);
    drop(binding);
    fixture.runtime.shutdown().await;
    tasks.close();
    tasks.wait().await;
}

struct HoldReplay(Mutex<Option<oneshot::Sender<RunAttempt<LoadAttempt>>>>);

impl EventPort<SessionLifecycleFact> for HoldReplay {
    fn send<'a>(&'a self, fact: SessionLifecycleFact) -> EventSendFuture<'a>
    where
        SessionLifecycleFact: 'a,
    {
        Box::pin(async move {
            if let SessionLifecycleFact::Replay { run, .. } = fact {
                let reached = self.0.lock().expect("replay gate").take();
                if let Some(reached) = reached {
                    let _test_gone = reached.send(run);
                }
                std::future::pending().await
            } else {
                Ok(())
            }
        })
    }
}

#[tokio::test]
async fn run_retirement_exits_the_real_replay_and_leaves_a_reopenable_slot() {
    let fixture = hub_runtime().await;
    let tasks = TaskTracker::new();
    let (owner, mut binding) = bind_fixture(&fixture.runtime, &tasks);
    let run = RunAttempt {
        generation: SessionGeneration::from_number(1),
        attempt: LoadAttempt(Uuid::now_v7()),
    };
    let old_stop = CancellationToken::new();
    let (reached, replay) = oneshot::channel();
    let (reply, abandoned) = oneshot::channel();
    binding
        .open(
            restore_request(&fixture, owner, run),
            Box::new(Reply(reply)),
            Arc::new(HoldReplay(Mutex::new(Some(reached)))),
            Box::pin(old_stop.clone().cancelled_owned()),
        )
        .expect("open into a physically blocked replay");
    assert_eq!(replay.await.expect("actual load reached replay"), run);
    assert_eq!(
        binding.opening_is_held(OpenAttempt::Restore(run)),
        Held::NotHeld(LifecycleRefusal::OpeningInProgress)
    );
    old_stop.cancel();
    assert!(
        abandoned.await.is_err(),
        "the exact retired task exited without an answer"
    );
    let Held::NotHeld(missing) = binding.opening_is_held(OpenAttempt::Restore(run)) else {
        panic!("retired attempt retained a hold");
    };
    assert_eq!(
        missing,
        LifecycleRefusal::BoundSessionNotLoaded,
        "a retired task must not retain a pending opening"
    );
    assert_eq!(missing.valid_moves(), &[LifecycleMove::LoadBoundSession]);
    let replacement = RunAttempt {
        attempt: LoadAttempt(Uuid::now_v7()),
        ..run
    };
    assert_eq!(
        load_fixture_binding(
            &fixture,
            &mut binding,
            owner,
            replacement,
            CancellationToken::new()
        )
        .await
        .1,
        ReplayCompleteness::Complete,
        "a fresh attempt on the live binding actually reopens"
    );
    assert_eq!(
        binding.opening_is_held(OpenAttempt::Restore(replacement)),
        Held::Held
    );
    assert_eq!(recorded_requests(&fixture.receipt, "session/load"), 2);
    assert_eq!(recorded_requests(&fixture.receipt, "session/close"), 0);
    binding.retire(replacement.generation);
    drop(binding);
    fixture.runtime.shutdown().await;
    tasks.close();
    tasks.wait().await;
}

#[tokio::test]
async fn a_retired_connection_overrides_a_still_held_restore() {
    let fixture = hub_runtime().await;
    let tasks = TaskTracker::new();
    let (owner, mut binding) = bind_fixture(&fixture.runtime, &tasks);
    let run = RunAttempt {
        generation: SessionGeneration::from_number(1),
        attempt: LoadAttempt(Uuid::now_v7()),
    };
    let (readback, _) =
        load_fixture_binding(&fixture, &mut binding, owner, run, CancellationToken::new()).await;
    assert_eq!(
        binding.opening_is_held(OpenAttempt::Restore(run)),
        Held::Held
    );
    fixture.runtime.retirement().cancel();
    // Standalone binding has no owner processing its loss report or retiring the table.
    assert_eq!(
        binding.opening_is_held(OpenAttempt::Restore(run)),
        Held::NotHeld(LifecycleRefusal::ConnectionRetired),
        "the retired writer dominates the still-held local opening"
    );
    let Err(refused) = binding.accept_settings(
        OpenAttempt::Restore(run),
        &AcceptedRunSettings {
            catalogue: readback.catalogue,
            router_auto_requested: false,
        },
    ) else {
        panic!("the owner must stop with this dead binding");
    };
    assert_eq!(refused, LifecycleRefusal::ConnectionRetired);
    assert_eq!(refused.valid_moves(), &[LifecycleMove::StopOwner]);
    let (reply, _answer) = oneshot::channel();
    let fresh = RunAttempt {
        generation: SessionGeneration::from_number(2),
        attempt: LoadAttempt(Uuid::now_v7()),
    };
    assert_eq!(
        binding.open(
            restore_request(&fixture, owner, fresh),
            Box::new(Reply(reply)),
            Arc::new(AcceptEvents),
            Box::pin(std::future::pending())
        ),
        Err(LifecycleRefusal::ConnectionRetired)
    );
    assert_eq!(recorded_requests(&fixture.receipt, "session/load"), 1);
    drop(binding);
    fixture.runtime.shutdown().await;
    tasks.close();
    tasks.wait().await;
}

#[tokio::test]
async fn a_settled_close_releases_the_bound_slot_before_host_retirement() {
    let fixture = hub_runtime_with(&["advertise-close"]).await;
    let tasks = TaskTracker::new();
    let (owner, mut binding) = bind_fixture(&fixture.runtime, &tasks);
    let run = RunAttempt {
        generation: SessionGeneration::from_number(1),
        attempt: LoadAttempt(Uuid::now_v7()),
    };
    let stop = CancellationToken::new();
    let (readback, _) =
        load_fixture_binding(&fixture, &mut binding, owner, run, stop.clone()).await;
    let settings = AcceptedRunSettings {
        catalogue: readback.catalogue,
        router_auto_requested: readback.router_auto_requested,
    };
    binding
        .accept_settings(OpenAttempt::Restore(run), &settings)
        .expect("prepare the exact restore");
    binding
        .activate(
            ActivationSetup::Restored(run),
            settings,
            Arc::new(AcceptEvents),
            Box::pin(stop.clone().cancelled_owned()),
        )
        .expect("activate the original run");

    let close = RunAttempt {
        generation: run.generation,
        attempt: CloseAttempt(Uuid::now_v7()),
    };
    let (reply, settled) = oneshot::channel();
    binding
        .close(close, Box::new(Reply(reply)))
        .expect("offer the exact close");
    assert_eq!(
        settled.await.expect("settled close"),
        CloseFact::Closed { run: close }
    );
    assert_eq!(
        binding.opening_is_held(OpenAttempt::Restore(run)),
        Held::NotHeld(LifecycleRefusal::BoundSessionNotLoaded),
        "the close result must release the terminal row before any Host retire"
    );

    let replacement = RunAttempt {
        attempt: LoadAttempt(Uuid::now_v7()),
        ..run
    };
    let (_, replay) =
        load_fixture_binding(&fixture, &mut binding, owner, replacement, stop.clone()).await;
    assert_eq!(replay, ReplayCompleteness::Complete);
    assert_eq!(recorded_requests(&fixture.receipt, "session/load"), 2);
    assert_eq!(recorded_requests(&fixture.receipt, "session/close"), 1);
    binding.retire(replacement.generation);
    drop(binding);
    fixture.runtime.shutdown().await;
    tasks.close();
    tasks.wait().await;
}

#[tokio::test]
async fn a_refused_live_close_reopens_only_for_its_exact_attempt() {
    let fixture = hub_runtime_with_launch(|receipt| {
        crate::external_provider_runtime::acp_scripted_fixture::launch_fixture_agent(
            "permission-mode-agent.ts",
            [
                receipt.display().to_string(),
                "cursor".into(),
                "no-directories".into(),
                "advertise-restore".into(),
                "advertise-close".into(),
                "hold-close-refusal".into(),
            ]
            .into(),
        )
    })
    .await;
    let close_count = || {
        std::fs::read(&fixture.receipt)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .and_then(|receipt| receipt["closes"].as_array().map(Vec::len))
    };
    let tasks = TaskTracker::new();
    let (owner, mut binding) = bind_fixture(&fixture.runtime, &tasks);
    let run = RunAttempt {
        generation: SessionGeneration::from_number(1),
        attempt: LoadAttempt(Uuid::now_v7()),
    };
    let stop = CancellationToken::new();
    let (readback, _) =
        load_fixture_binding(&fixture, &mut binding, owner, run, stop.clone()).await;
    let settings = AcceptedRunSettings {
        catalogue: readback.catalogue,
        router_auto_requested: readback.router_auto_requested,
    };
    binding
        .accept_settings(OpenAttempt::Restore(run), &settings)
        .expect("prepare the exact restore");
    binding
        .activate(
            ActivationSetup::Restored(run),
            settings,
            Arc::new(AcceptEvents),
            Box::pin(stop.clone().cancelled_owned()),
        )
        .expect("activate the live run");

    let close = RunAttempt {
        generation: run.generation,
        attempt: CloseAttempt(Uuid::now_v7()),
    };
    let wire = fixture.runtime.client.owner_wire();
    let capacity = wire.hold_writer_capacity_for_test();
    let (reply, unused) = oneshot::channel();
    assert_eq!(
        binding.close(close, Box::new(Reply(reply))),
        Err(LifecycleRefusal::Writer(WriterState::Full))
    );
    assert!(unused.await.is_err());
    assert_eq!(
        binding.opening_is_held(OpenAttempt::Restore(run)),
        Held::NotHeld(LifecycleRefusal::OpeningActive),
        "failed close admission must preserve the active opening"
    );
    drop(capacity);

    let (reply, refusal) = oneshot::channel();
    binding
        .close(close, Box::new(Reply(reply)))
        .expect("queue real close");
    while close_count() != Some(1) {
        tokio::task::yield_now().await;
    }
    let next_close = RunAttempt {
        attempt: CloseAttempt(Uuid::now_v7()),
        ..close
    };
    let (reply, _unused) = oneshot::channel();
    assert_eq!(
        binding.close(next_close, Box::new(Reply(reply))),
        Err(LifecycleRefusal::RouteClosing)
    );
    node_test_fixture::release_fixture(&fixture.receipt, ".release-close")
        .expect("let the provider refuse the close");
    assert_eq!(
        refusal.await.expect("exact reply"),
        CloseFact::RefusedStillLive { run: close }
    );
    for wrong in [
        next_close,
        RunAttempt {
            generation: SessionGeneration::from_number(2),
            ..close
        },
    ] {
        binding.admit_again(wrong);
        let (reply, _unused) = oneshot::channel();
        assert_eq!(
            binding.close(next_close, Box::new(Reply(reply))),
            Err(LifecycleRefusal::CloseAlreadyRefused),
            "a wrong close identity cleared the original route marker"
        );
    }
    binding.admit_again(close);
    assert_eq!(
        binding.opening_is_held(OpenAttempt::Restore(run)),
        Held::NotHeld(LifecycleRefusal::OpeningActive)
    );
    let (reply, refusal) = oneshot::channel();
    binding
        .close(next_close, Box::new(Reply(reply)))
        .expect("exact admit-again releases the real writer route");
    assert_eq!(
        refusal.await.expect("next real close reached the provider"),
        CloseFact::RefusedStillLive { run: next_close }
    );
    assert_eq!(close_count(), Some(2));
    binding.admit_again(next_close);
    fixture
        .runtime
        .retire_provider_route_for_test(owner.incarnation, run.generation);
    let (reply, _unused) = oneshot::channel();
    let no_route = binding
        .close(close, Box::new(Reply(reply)))
        .expect_err("the exact wire route is gone");
    assert_eq!(no_route, LifecycleRefusal::BoundRouteUnavailable);
    assert_eq!(no_route.valid_moves(), &[LifecycleMove::Retire]);
    binding.retire(run.generation);
    assert_eq!(close_count(), Some(2));
    drop(binding);
    fixture.runtime.shutdown().await;
    tasks.close();
    tasks.wait().await;
}

#[cfg(unix)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn restore_close_and_connection_loss_while_mode_and_fast_off_wait_preserve_attempt_stamps() {
    check_restore_setter_retirement("mode", true).await;
    check_restore_setter_retirement("mode", false).await;
    check_restore_setter_retirement("fast", true).await;
    check_restore_setter_retirement("fast", false).await;
}

#[cfg(unix)]
async fn check_restore_setter_retirement(setting: &str, close: bool) {
    use crate::provider_test_support::{
        AcpFixtureScript, bind_scripted_provider, fixture_runtime_for,
    };
    use acp_client_runtime::owner_wire::OpeningPausePoint;
    use collaboration_contracts::ProviderConversationBackend;
    use collaboration_protocol::{
        ConversationCloseRequest, ConversationCreateRequest, ConversationLoadRequest,
        ConversationOperationSettlement, ConversationOperationWaitOutput,
        ConversationOperationWaitRequest, ProviderOperationEffect, ProviderRequestedPolicy,
        ProviderRequestedSettings, ProviderWorkingDirectory, RouterAccess, SessionId, SessionRef,
    };
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle,
        session_owner::{
            OwnerEvent, RemoteEffect, RestoreDisposition, RestoreFailure, RestorePhase,
        },
    };
    use serde_json::json;
    use switchboard_session_store::ProviderOperationStore;

    let root = tempfile::tempdir().expect("fixture root");
    let receipt = root.path().join("setter.jsonl");
    let setter_socket = root.path().join("setter.sock");
    let setter_gate = tokio::net::UnixListener::bind(&setter_socket).expect("bind setter gate");
    let socket = root.path().join("s.sock");
    let gate = tokio::net::UnixListener::bind(&socket).expect("bind the peer-loss gate");
    let (category, initial, requested) = if setting == "mode" {
        ("mode", "ask", "plan")
    } else {
        ("model_config", "on", "off")
    };
    let catalogue = |current| {
        json!({"configOptions": [{
            "id": setting, "name": setting, "category": category, "type": "select",
            "currentValue": current,
            "options": [{"value": initial, "name": initial}, {"value": requested, "name": requested}],
        }]})
    };
    let session = "held-restore-session";
    let mut created = catalogue(initial);
    created["sessionId"] = json!(session);
    let params = json!({"sessionId": session, "configId": setting, "value": requested});
    let fixture = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond("init", json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"close": {}}}}))
        .expect_request("create", "session/new", json!({}))
        .respond("create", created)
        .expect_request("configure", "session/set_config_option", params.clone())
        .respond("configure", catalogue(requested))
        .expect_request("load", "session/load", json!({"sessionId": session}))
        .respond("load", catalogue(initial))
        .expect_recorded_request("setting", "session/set_config_option", params, &receipt)
        .wait_for_socket_signal(&setter_socket);
    let fixture = if close {
        fixture
            .expect_request("close", "session/close", json!({"sessionId": session}))
            .respond("close", json!({}))
            .respond("setting", catalogue(requested))
    } else {
        fixture.wait_for_socket_signal(&socket).exit()
    };
    let binding = switchboard_session_store::store_fixture::mock_binding();
    let store = Arc::new(tokio::sync::Mutex::new(
        ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("fixture store"),
    ));
    let (host, _) = bind_scripted_provider(
        binding.clone(),
        fixture.launch(),
        store,
        Arc::new(acp_provider_adapters::StandardAcpBehavior),
        crate::external_provider_runtime::acp_scripted_fixture::manual_clock(),
    )
    .await
    .expect("compose an ACP Host");
    let target = SessionRef {
        endpoint: binding.endpoint.clone(),
        session_id: SessionId::try_from(session.to_owned()).expect("peer session"),
    };
    let runtime = fixture_runtime_for(&host, &target.endpoint).expect("provider runtime");
    let directory =
        ProviderWorkingDirectory::try_from(root.path().display().to_string()).expect("cwd");
    let policy = ProviderRequestedPolicy {
        access: RouterAccess::WriteRestricted,
    };
    let wait = |operation_id| ConversationOperationWaitRequest {
        operation_id,
        timeout_seconds: 60.try_into().expect("wait budget"),
    };
    let create = OperationId::generate();
    host.create(ConversationCreateRequest {
        operation_id: create.clone(),
        endpoint: target.endpoint.clone(),
        generation: Some(binding.generation.clone()),
        working_directory: directory.clone(),
        created_by: target.clone().into(),
        approver: target.clone().into(),
        requested_policy: policy.clone(),
        settings: Some(ProviderRequestedSettings {
            mode: Some(if setting == "mode" { requested } else { "auto" }.to_owned()),
            fast: (setting == "fast").then(|| requested.to_owned()),
            ..Default::default()
        }),
        work_roots: vec![],
        target_machine_id: None,
        full_access_approval_id: None,
    })
    .await
    .expect("create configured session");
    assert!(
        matches!(host.wait(wait(create)).await.expect("initial create succeeds").output,
        ConversationOperationWaitOutput::Available { settlement: ConversationOperationSettlement::Created { target: created, .. } } if created == target)
    );
    let owner = host.session_owner_for(&target).expect("registered owner");
    let mut snapshots = owner.snapshots();
    let SessionLifecycle::Live { generation } = snapshots.borrow().lifecycle else {
        panic!("created run is not live");
    };
    owner
        .report_event(OwnerEvent::RunLost(generation))
        .expect("retire the first run while retaining its Fast Off preference");
    snapshots
        .wait_for(|snapshot| snapshot.lifecycle == SessionLifecycle::NotLoaded { last: generation })
        .await
        .expect("first run retired");
    let wire = runtime.client.owner_wire();
    let take = wire.pause_opening_for_test(OpeningPausePoint::BeforeSetterTake);
    let restore = OperationId::generate();
    host.load(ConversationLoadRequest {
        operation_id: restore.clone(),
        target: target.clone(),
        generation: Some(binding.generation.clone()),
        working_directory: directory,
        requested_by: target.clone().into(),
        approver: target.clone().into(),
        requested_policy: policy,
    })
    .await
    .expect("restore is admitted");
    take.reached
        .await
        .expect("restore reached the exact setter writer boundary");
    let reply = wire.hold_taken_reply_for_test();
    take.release
        .send(())
        .expect("let the ordered writer take the setter");
    reply
        .reached
        .await
        .expect("hold the taken setter reply across retirement");
    let pending = host.wait(wait(restore.clone()));
    tokio::pin!(pending);
    tokio::select! {
        connected = setter_gate.accept() => {
            let (mut release, _) = connected.expect("peer recorded the setter");
            tokio::io::AsyncWriteExt::write_all(&mut release, b"1")
                .await
                .expect("release setter gate");
            let mut closed = [0u8; 1];
            assert_eq!(
                tokio::io::AsyncReadExt::read(&mut release, &mut closed)
                    .await
                    .expect("peer exited setter gate"),
                0
            );
        }
        result = &mut pending => panic!("restore settled before its {setting} write: {result:?}"),
    }
    let loading = owner.snapshots().borrow().lifecycle;
    let SessionLifecycle::Loading {
        generation,
        attempt,
        ..
    } = loading
    else {
        panic!("{setting} reply was held but restore is {loading:?}");
    };
    assert_eq!(
        attempt,
        LoadAttempt(Uuid::parse_str(restore.as_str()).expect("operation UUID"))
    );

    if close {
        let operation_id = OperationId::generate();
        host.close(ConversationCloseRequest {
            operation_id: operation_id.clone(),
            target: target.clone(),
            generation: Some(binding.generation),
            requested_by: target.clone().into(),
            approver: target.clone().into(),
        })
        .await
        .expect("close is admitted while the setter waits");
        assert!(matches!(
            host.wait(wait(operation_id))
                .await
                .expect("peer confirms close")
                .output,
            ConversationOperationWaitOutput::Available {
                settlement: ConversationOperationSettlement::Closed {
                    router_closed: false,
                    ..
                }
            }
        ));
    } else {
        let (disconnect, _) = gate
            .accept()
            .await
            .expect("peer read setting and waits to exit");
        drop(disconnect);
    }
    let failure = pending.await.expect_err("the pending restore is retired");
    assert_eq!(failure.operation_id, Some(restore));
    assert_eq!(failure.effect, ProviderOperationEffect::Applied);
    let settled = owner
        .snapshots()
        .borrow()
        .last_restore
        .clone()
        .expect("restore settlement");
    assert_eq!(
        settled.attempt,
        RunAttempt {
            generation,
            attempt
        }
    );
    assert_eq!(settled.phase, RestorePhase::Attempted);
    assert_eq!(
        settled.disposition,
        RestoreDisposition::Retired {
            failure: if close {
                RestoreFailure::Closed
            } else {
                RestoreFailure::Disconnected
            },
            remote: RemoteEffect::Applied,
        }
    );
    assert_eq!(
        owner.snapshots().borrow().lifecycle,
        SessionLifecycle::NotLoaded { last: generation }
    );
    reply
        .release
        .send(())
        .expect("allow the retired setter reply to settle");
    host.shutdown().await.expect("stop fixture Host");
}
