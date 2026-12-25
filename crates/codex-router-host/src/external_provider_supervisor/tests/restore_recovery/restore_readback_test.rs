use super::*;
use acp_client_runtime::{
    AutoPermissionMode, ModelMetadataSource, PreparedCompact, ProviderBehavior, ProviderError,
    ProviderFacts, ProviderInitializationAuthentication, ProviderUpdate,
};
use acp_provider_adapters::{CursorAcpBehavior, StandardAcpBehavior};

use collaboration_protocol::ProviderSessionInspectRequest;
use provider_session_machines::ModelReasoningMetadata;
use provider_session_machines::{
    ProviderSettingKind,
    session_owner::{ObservationCause, SettingSave},
};
use session_event_model::{PromptContent, ProviderSubmission};
use std::{
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};

#[tokio::test]
async fn a_ready_host_restore_publishes_the_setters_catalogue_and_keeps_saved_setup() {
    let rig = RestoreRig::new();
    rig.seed_session().await;
    let mut store = rig.store().await;
    let mut record = store
        .session_record(&rig.target)
        .await
        .expect("read session setup")
        .expect("seeded session");
    record.resume.requested_mode = Some("plan".to_owned());
    store
        .record_session(&record)
        .await
        .expect("seed saved Plan mode");
    drop(store);
    let host = rig.open_host("restored-in-auto").await;

    rig.assert_loads(&host).await;
    assert_eq!(
        rig.wire_receipt()["modeRequests"],
        serde_json::json!([{"sessionId":rig.target.session_id,"value":"plan"}]),
    );
    let shown = host
        .inspect_session(ProviderSessionInspectRequest {
            target: rig.target.clone(),
        })
        .await
        .expect("read active catalogue");
    assert_eq!(
        shown
            .settings_catalog
            .expect("ready session settings")
            .current_mode
            .as_deref(),
        Some("plan"),
    );
    let owner = host
        .session_owner_for(&rig.target)
        .expect("ready session owner");
    assert_eq!(
        owner
            .catalog()
            .await
            .expect("active ACP catalogue")
            .effective_settings()
            .mode
            .as_deref(),
        Some("plan"),
        "the ready Host routes subsequent work with the setter's catalogue",
    );
    let saved = rig
        .store()
        .await
        .session_record(&rig.target)
        .await
        .expect("read stored setup after load")
        .expect("saved session remains");
    assert_eq!(saved.resume, record.resume);
    host.shutdown().await.expect("fixture shutdown");
}

enum RestoreModeReplyTiming {
    BeforeDeadline,
    AtDeadline,
    AfterDeadline,
    AfterReplacement(Arc<tokio::sync::Notify>),
}

struct RestoreModeReplyClock {
    manual: Arc<ManualClock>,
    wire_receipt: PathBuf,
    timing: RestoreModeReplyTiming,
    decoded_mode_reply: AtomicBool,
}

impl ProviderBehavior for RestoreModeReplyClock {
    fn initialization_authentication(&self) -> ProviderInitializationAuthentication {
        StandardAcpBehavior.initialization_authentication()
    }

    fn can_reuse_setting_confirmation(&self, kind: ProviderSettingKind) -> bool {
        if matches!(self.timing, RestoreModeReplyTiming::AfterReplacement(_)) {
            return StandardAcpBehavior.can_reuse_setting_confirmation(kind);
        }
        CursorAcpBehavior.can_reuse_setting_confirmation(kind)
    }

    fn model_metadata_source(&self) -> ModelMetadataSource {
        if let RestoreModeReplyTiming::AfterReplacement(decoded) = &self.timing {
            // Only the final reply can arrive once the test arms its listener.
            decoded.notify_waiters();
            return StandardAcpBehavior.model_metadata_source();
        }
        let mode_was_written = std::fs::read(&self.wire_receipt)
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok())
            .is_some_and(|wire| {
                if matches!(self.timing, RestoreModeReplyTiming::AfterDeadline) {
                    return wire["method"] == "session/set_config_option";
                }
                wire.get("modeRequests")
                    .and_then(|rows| rows.as_array())
                    .is_some_and(|rows| !rows.is_empty())
            });
        if mode_was_written
            && !self.decoded_mode_reply.swap(true, Ordering::Relaxed)
            && matches!(self.timing, RestoreModeReplyTiming::AtDeadline)
        {
            // The fixture records its mode request before replying. Catalogue
            // decoding and completion send run in one poll on this test's
            // current-thread runtime, so the deadline and reply are both
            // ready when the owner next runs.
            self.manual
                .advance(Duration::from_secs(30))
                .expect("reach the Mode deadline while decoding its reply");
        }
        StandardAcpBehavior.model_metadata_source()
    }

    fn decode_model_metadata(&self, value: &serde_json::Value) -> ModelReasoningMetadata {
        StandardAcpBehavior.decode_model_metadata(value)
    }

    fn auto_permission_mode(&self) -> AutoPermissionMode {
        if matches!(self.timing, RestoreModeReplyTiming::AfterReplacement(_)) {
            return StandardAcpBehavior.auto_permission_mode();
        }
        CursorAcpBehavior.auto_permission_mode()
    }

    fn observe(&self, update: ProviderUpdate) -> Result<ProviderFacts, ProviderError> {
        StandardAcpBehavior.observe(update)
    }

    fn prepare(&self, submission: ProviderSubmission) -> Result<Vec<PromptContent>, ProviderError> {
        StandardAcpBehavior.prepare(submission)
    }

    fn compact(&self) -> Result<PreparedCompact, ProviderError> {
        StandardAcpBehavior.compact()
    }
}

#[tokio::test(flavor = "current_thread")]
async fn a_restore_mode_reply_already_queued_at_the_deadline_adopts_auto_mode() {
    assert_restore_mode_reply(RestoreModeReplyTiming::AtDeadline).await;
}

#[tokio::test(flavor = "current_thread")]
async fn a_restore_mode_reply_accepted_before_the_deadline_adopts_auto_mode() {
    assert_restore_mode_reply(RestoreModeReplyTiming::BeforeDeadline).await;
}

async fn assert_restore_mode_reply(timing: RestoreModeReplyTiming) {
    let rig = RestoreRig::new();
    rig.seed_session().await;
    let scratch = rig.root.path().join("scratch");
    std::fs::create_dir(&scratch).expect("saved scratch directory");
    let mut store = rig.store().await;
    let mut record = store
        .session_record(&rig.target)
        .await
        .expect("read session setup")
        .expect("seeded session");
    record.resume.requested_mode = Some("auto".to_owned());
    record.resume.scratch_folder = Some(
        ProviderWorkingDirectory::try_from(scratch.display().to_string())
            .expect("saved scratch path"),
    );
    store
        .record_session(&record)
        .await
        .expect("seed saved Auto");
    drop(store);
    let adapter = Arc::new(RestoreModeReplyClock {
        manual: rig.clock.clone(),
        wire_receipt: rig.root.path().join("wire.json"),
        timing,
        decoded_mode_reply: AtomicBool::new(false),
    });
    let (host, hub) = rig
        .open_host_with_fixture_arguments(&[], adapter.clone())
        .await;

    let restore = OperationId::generate();
    host.load(rig.load_request(restore.clone()))
        .await
        .expect("restore admitted");
    let owner = host.session_owner_for(&rig.target).expect("loaded owner");
    let snapshot = owner
        .snapshots()
        .wait_for(|snapshot| snapshot.last_restore.is_some())
        .await
        .expect("owner settles the restore")
        .clone();
    assert!(adapter.decoded_mode_reply.load(Ordering::Relaxed));
    let outcome = snapshot
        .last_restore
        .expect("settled restore")
        .observed
        .get(&ProviderSettingKind::Mode)
        .expect("mode evidence")
        .clone();
    assert_eq!(outcome.cause, None);
    let hub_target: message_board::SessionRef =
        serde_json::from_value(serde_json::to_value(&rig.target).expect("target JSON"))
            .expect("hub target");
    let first_mode = loop {
        let attachment = hub
            .attach_loaded_live(&hub_target)
            .await
            .expect("attach to restored history");
        if let Some(mode) = attachment.snapshot.into_iter().find_map(|entry| {
            if let session_event_model::SessionEvent::SettingsChanged { settings } = entry.event {
                settings.mode
            } else {
                None
            }
        }) {
            break mode;
        }
        tokio::task::yield_now().await;
    };
    assert_eq!(
        first_mode, "agent",
        "Host preparation uses only the catalogue accepted by the owner"
    );

    owner
        .snapshots()
        .wait_for(|snapshot| {
            snapshot
                .projection
                .settings
                .as_ref()
                .is_some_and(|settings| settings.mode.as_deref() == Some("agent"))
        })
        .await
        .expect("the current live mode reply is accepted");
    let active = owner.catalog().await.expect("active catalogue");
    assert_eq!(
        active.effective_settings().mode.as_deref(),
        Some("agent"),
        "the same live run accepts its still-current mode observation",
    );
    let ConversationOperationWaitOutput::Available {
        settlement:
            ConversationOperationSettlement::Loaded {
                effective_settings, ..
            },
    } = host
        .wait(wait_request(restore))
        .await
        .expect("the Host publishes restore settlement")
        .output
    else {
        panic!("expected a loaded session")
    };
    let reported = serde_json::json!(effective_settings);
    assert!(reported.get("notRestored").is_none());
    let edit = serde_json::json!({"kind":"edit","locations":[{"path":scratch.join("note.txt")}]});
    let input = OperationId::generate();
    host.prompt(rig.prompt_request(input.clone(), &edit.to_string()))
        .await
        .expect("prompt admitted");
    let refusal = host
        .wait(wait_request(input))
        .await
        .expect_err("the restored Cursor edit requires approval");
    assert_eq!(
        refusal.kind,
        collaboration_protocol::ConversationOperationFailureKind::PermissionRejected
    );
    assert_eq!(
        String::from(refusal.message),
        "approvals are not available on this build"
    );
    assert_eq!(
        rig.wire_receipt()
            .pointer("/permissionAnswers/0/answer/outcome"),
        Some(&serde_json::json!({"outcome":"cancelled"})),
        "adopting auto mode must not auto-allow a scratch edit",
    );
    host.shutdown().await.expect("fixture shutdown");
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn a_restore_mode_deadline_publishes_load_catalogue_before_the_late_reply() {
    use crate::provider_test_support::{AcpFixtureScript, bind_scripted_provider};
    use serde_json::json;
    use session_event_model::SessionEvent;

    let rig = RestoreRig::new();
    rig.seed_session().await;
    let mut store = rig.store().await;
    let mut record = store.session_record(&rig.target).await.unwrap().unwrap();
    record.resume.requested_mode = Some("auto".to_owned());
    store.record_session(&record).await.unwrap();

    let socket = rig.root.path().join("mode.sock");
    let gate = tokio::net::UnixListener::bind(&socket).expect("bind mode reply gate");
    let receipt = rig.root.path().join("mode.jsonl");
    let catalogue = |current: &str| {
        json!({"configOptions": [{
            "id": "mode", "name": "Mode", "category": "mode", "type": "select",
            "currentValue": current,
            "options": [{"value":"ask","name":"ask"}, {"value":"agent","name":"agent"}],
        }]})
    };
    let script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true}}),
        )
        .expect_request(
            "load",
            "session/load",
            json!({"sessionId":rig.target.session_id}),
        )
        .respond("load", catalogue("ask"))
        .expect_recorded_request(
            "mode",
            "session/set_config_option",
            json!({"sessionId":rig.target.session_id, "configId":"mode", "value":"agent"}),
            &receipt,
        )
        .wait_for_socket_signal(&socket)
        .respond("mode", catalogue("agent"));
    let adapter = Arc::new(RestoreModeReplyClock {
        manual: rig.clock.clone(),
        wire_receipt: receipt,
        timing: RestoreModeReplyTiming::AfterDeadline,
        decoded_mode_reply: AtomicBool::new(false),
    });
    let (host, hub) = bind_scripted_provider(
        binding(),
        script.launch(),
        Arc::new(tokio::sync::Mutex::new(store)),
        adapter.clone(),
        rig.clock.clone(),
    )
    .await
    .expect("scripted restore with a held reply");
    let restore = OperationId::generate();
    let deadline = rig.clock.monotonic_now().after(Duration::from_secs(30));
    host.load(rig.load_request(restore.clone()))
        .await
        .expect("restore admitted");
    let settlement = host.wait(collaboration_protocol::ConversationOperationWaitRequest {
        operation_id: restore,
        timeout_seconds: 60.try_into().expect("wait beyond the Mode deadline"),
    });
    tokio::pin!(settlement);
    let (release, _) = tokio::select! {
        connected = gate.accept() => connected.expect("agent received the mode request"),
        result = &mut settlement => panic!("restore settled before the mode request: {result:?}"),
    };
    rig.clock.not_due_check_now(deadline).await;
    rig.clock.advance(Duration::from_secs(30)).unwrap();
    let ConversationOperationWaitOutput::Available {
        settlement:
            ConversationOperationSettlement::Loaded {
                effective_settings, ..
            },
    } = settlement.await.unwrap().output
    else {
        panic!("expected a loaded session")
    };
    assert_eq!(
        json!(effective_settings)["notRestored"],
        json!([{"setting":"mode","wanted":"auto","reason":"noAnswer"}])
    );
    let owner = host.session_owner_for(&rig.target).expect("restored owner");
    let mut snapshots = owner.snapshots();
    let restored = snapshots
        .borrow()
        .last_restore
        .clone()
        .expect("restore outcome");
    assert_eq!(
        restored.observed[&ProviderSettingKind::Mode].cause,
        Some(ObservationCause::NoAnswer)
    );
    let target = collaboration_protocol::ProviderIdentity::session_to_board(&rig.target).unwrap();
    let mut reader = hub.attach_loaded_live(&target).await.unwrap();
    let initial = reader.snapshot.iter().find_map(|fact| match &fact.event {
        SessionEvent::SettingsChanged { settings } => settings.mode.clone(),
        _ => None,
    });
    let first_mode = match initial {
        Some(mode) => mode,
        None => loop {
            if let SessionEvent::SettingsChanged { settings } =
                reader.receiver.recv().await.unwrap().event
                && let Some(mode) = settings.mode
            {
                break mode;
            }
        },
    };
    assert_eq!(first_mode, "ask");
    assert!(!adapter.decoded_mode_reply.load(Ordering::Relaxed));

    // EOF releases the agent only after both the deadline decision and its publication.
    drop(release);
    snapshots
        .wait_for(|snapshot| {
            snapshot
                .projection
                .settings
                .as_ref()
                .is_some_and(|settings| settings.mode.as_deref() == Some("agent"))
        })
        .await
        .expect("the late setting reaches the same live owner");
    assert!(adapter.decoded_mode_reply.load(Ordering::Relaxed));
    assert_eq!(
        owner
            .catalog()
            .await
            .unwrap()
            .effective_settings()
            .mode
            .as_deref(),
        Some("agent")
    );
    assert_eq!(snapshots.borrow().last_restore.as_ref(), Some(&restored));
    host.shutdown().await.expect("fixture shutdown");
}

#[tokio::test]
async fn a_stale_restore_activation_failure_leaves_the_newer_run_live() {
    let rig = RestoreRig::new();
    let host = rig.open_host("restored-in-auto").await;
    let runtime = crate::provider_test_support::fixture_runtime_for(&host, &rig.target.endpoint)
        .expect("runtime");
    let session_id = String::from(rig.target.session_id.clone());
    let (reached, release) = runtime.preparation_fixture.pause_restore();
    let earlier = runtime.load_session(session_id.clone(), rig.root.path().to_path_buf());
    tokio::pin!(earlier);
    tokio::select! {
        entered = reached => entered.expect("the first ACP actor registered"),
        result = &mut earlier => panic!("first load finished before restore preparation: {result:?}"),
    }
    let replacement = async {
        runtime
            .release_session(session_id.clone())
            .await
            .expect("release the first run");
        runtime
            .load_session(session_id.clone(), rig.root.path().to_path_buf())
            .await
            .expect("activate the replacement");
        release.send(()).expect("finish old activation");
    };
    let (earlier, ()) = tokio::join!(earlier, replacement);

    assert!(
        matches!(
            earlier,
            Err(crate::ExternalProviderRuntimeError::SessionReleased)
        ),
        "{earlier:?}"
    );
    assert!(matches!(
        runtime.session_activity(session_id).await,
        Ok(crate::ProviderSessionActivity::Idle)
    ));
    host.shutdown().await.expect("stop Host");
}

#[cfg(unix)]
#[tokio::test(flavor = "current_thread")]
async fn late_mode_answer_for_retired_and_replaced_run_through_moved_path_frees_only_old_fence() {
    use crate::{
        provider_test_support::{AcpFixtureScript, bind_scripted_provider},
        session_owner_door::OwnerDoorError,
    };
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle,
        session_owner::{
            OwnerSetting, RemoteEffect, RunAttempt, SessionOwnerCommand, SessionOwnerRefusal,
            SessionOwnerRejection, SessionOwnerReply, SettingEffectInProgress,
        },
        session_setting_machine::{SettingApplication, SettingValueId},
    };
    use serde_json::json;
    use session_event_model::{InputId, SessionEvent};

    let rig = RestoreRig::new();
    rig.seed_session().await;
    let mut store = rig.store().await;
    let mut saved = store
        .session_record(&rig.target)
        .await
        .expect("read setup")
        .expect("seeded session");
    saved.resume.requested_mode = Some("plan".to_owned());
    store
        .record_session(&saved)
        .await
        .expect("request Plan on restore");
    let receipt = rig.root.path().join("mode.jsonl");
    let socket = rig.root.path().join("m.sock");
    let gate = tokio::net::UnixListener::bind(&socket).expect("bind the late-reply gate");
    let catalogue = |current, modes: &[&str]| {
        json!({"configOptions": [{
            "id": "mode", "name": "Mode", "category": "mode", "type": "select",
            "currentValue": current,
            "options": modes.iter().map(|mode| json!({"value": mode, "name": mode})).collect::<Vec<_>>(),
        }]})
    };
    let session = json!({"sessionId": rig.target.session_id});
    let script = AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond("init", json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"close": {}}}}))
        .expect_request("first", "session/load", session.clone())
        .respond("first", catalogue("ask", &["ask", "plan"]))
        .expect_recorded_request("old-mode", "session/set_config_option", json!({"sessionId": rig.target.session_id,"configId":"mode","value":"plan"}), &receipt)
        .wait_for_socket_signal(&socket)
        .expect_request("retire", "session/close", session.clone())
        .respond("retire", json!({}))
        .expect_request("second", "session/load", session)
        .respond("second", catalogue("ask", &["ask"]))
        .wait_for_socket_signal(&socket)
        .respond("old-mode", catalogue("plan", &["ask", "plan"]));
    let decoded = Arc::new(tokio::sync::Notify::new());
    let (host, hub) = bind_scripted_provider(
        binding(),
        script.launch(),
        Arc::new(tokio::sync::Mutex::new(store)),
        Arc::new(RestoreModeReplyClock {
            manual: rig.clock.clone(),
            wire_receipt: receipt.clone(),
            timing: RestoreModeReplyTiming::AfterReplacement(decoded.clone()),
            decoded_mode_reply: AtomicBool::new(false),
        }),
        rig.clock.clone(),
    )
    .await
    .expect("compose real ACP and owner ports");
    let first = OperationId::generate();
    let deadline = rig.clock.monotonic_now().after(Duration::from_secs(30));
    host.load(rig.load_request(first.clone()))
        .await
        .expect("first restore admitted");
    let first_wait = host.wait(collaboration_protocol::ConversationOperationWaitRequest {
        operation_id: first,
        timeout_seconds: 60.try_into().expect("wait beyond the Mode deadline"),
    });
    tokio::pin!(first_wait);
    tokio::select! {
        connected = gate.accept() => drop(connected.expect("peer recorded the first Mode request")),
        result = &mut first_wait => panic!("first run settled before writing Mode: {result:?}"),
    }
    rig.clock.not_due_check_now(deadline).await;
    rig.clock
        .advance(Duration::from_secs(30))
        .expect("expire the first restore's Mode wait");
    assert!(matches!(
        first_wait
            .await
            .expect("first run settles without Mode answer")
            .output,
        ConversationOperationWaitOutput::Available {
            settlement: ConversationOperationSettlement::Loaded { .. }
        }
    ));
    let owner = host.session_owner_for(&rig.target).expect("stable owner");
    let snapshots = owner.snapshots();
    let first = snapshots
        .borrow()
        .last_restore
        .clone()
        .expect("first restore result");
    assert_eq!(
        first.observed[&ProviderSettingKind::Mode].cause,
        Some(ObservationCause::NoAnswer)
    );
    let close = OperationId::generate();
    host.close(ConversationCloseRequest {
        operation_id: close.clone(),
        target: rig.target.clone(),
        generation: Some(generation()),
        requested_by: rig.target.clone().into(),
        approver: rig.target.clone().into(),
    })
    .await
    .expect("retire the first run");
    assert!(matches!(
        host.wait(wait_request(close))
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
    rig.assert_loads(&host).await;
    let (release, _) = gate
        .accept()
        .await
        .expect("peer waits to send the old reply");
    let replacement = snapshots.borrow().clone();
    let SessionLifecycle::Live { generation } = replacement.lifecycle else {
        panic!("restore did not activate the replacement run");
    };
    assert!(generation > first.attempt.generation);
    let board = collaboration_protocol::ProviderIdentity::session_to_board(&rig.target)
        .expect("board session");
    let prior_catalogue = owner.catalog().await.expect("replacement catalogue");
    assert_eq!(
        prior_catalogue.effective_settings().mode.as_deref(),
        Some("ask")
    );
    let operation = uuid::Uuid::now_v7();
    let setting = OwnerSetting {
        change: RunAttempt {
            generation,
            attempt: SettingApplication(operation),
        },
        kind: ProviderSettingKind::Mode,
    };
    let probe = SessionOwnerCommand::SetInContext {
        input: InputId::generate(),
        setting,
        value: SettingValueId("ask".into()),
        expected_model: None,
        reuse_confirmed: true,
    };
    let is_fenced = |error: &OwnerDoorError| {
        matches!(
            error,
            OwnerDoorError::Refused {
                rejection: SessionOwnerRejection::Refused(
                    SessionOwnerRefusal::SettingEffectInProgress(
                        SettingEffectInProgress::FencedSetting(_)
                    )
                ),
                ..
            }
        )
    };
    assert!(
        matches!(owner.settle(operation, probe.clone()).await,
        Err(error) if is_fenced(&error)),
        "old Mode is still fenced"
    );
    // Clearing a retired fence leaves the snapshot identical. The decoder
    // queues the Mode completion in the same poll on this current-thread
    // runtime, and the owner drains completions before commands.
    let late_reply = decoded.notified();
    drop(release);
    late_reply.await;
    let released = owner
        .settle(operation, probe)
        .await
        .expect("the old reply releases its fence");
    assert!(matches!(released.reply,
        SessionOwnerReply::SettingFinished { setting: exact, remote: RemoteEffect::Applied, save: SettingSave::NothingToSave } if exact == setting));
    assert_eq!(*snapshots.borrow(), replacement);
    assert_eq!(
        owner.catalog().await.expect("same live catalogue"),
        prior_catalogue
    );
    assert!(!hub.attach_loaded_live(&board).await.expect("published history").snapshot.iter().any(|fact| {
        matches!(&fact.event, SessionEvent::SettingsChanged { settings } if settings.mode.as_deref() == Some("plan"))
    }));
    assert_eq!(
        std::fs::read_to_string(&receipt)
            .expect("recorded mode traffic")
            .lines()
            .count(),
        1
    );
    host.shutdown().await.expect("stop fixture Host");
}
