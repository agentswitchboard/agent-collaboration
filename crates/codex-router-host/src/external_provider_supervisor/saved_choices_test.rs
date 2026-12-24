//! Exercise the real owner, store, ACP writer, readback and post-load settings authority.
use super::*;
use crate::provider_test_support::AcpFixtureScript;
use provider_session_machines::session_owner::{
    ObservationCause, ObservedSetting, RestoreDisposition, SessionOwnerReply,
};
use serde_json::Value;
use session_event_model::SettingApplicationIntent::{ExplicitChange, TurnContext};
use switchboard_session_store_contracts::ProviderSessionResumeInputs;

const SESSION: &str = "fixture-session";
const NEON: &str = "gemini-4-neon";
const OTHER: &str = "gemini-4-hydrogen";

fn catalogue(model: &str, effort: &str, fast: &str) -> Value {
    let select = |id: &str, category: &str, current: &str, values: &[&str]| {
        json!({
            "id":id,"name":id,"category":category,"type":"select","currentValue":current,
            "options":values.iter().map(|value|json!({"value":value,"name":value})).collect::<Vec<_>>()
        })
    };
    json!({"configOptions":[select("model","model",model,&[NEON,OTHER]),
        select("thought_level","thought_level",effort,&["low","high"]),
        select("fast","model_config",fast,&["off","on"])]})
}

fn load_script() -> AcpFixtureScript {
    AcpFixtureScript::new()
        .expect_request("init","initialize",json!({"protocolVersion":1}))
        .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}}))
        .expect_request("load","session/load",json!({"sessionId":SESSION}))
        .respond("load",catalogue(NEON,"high","off"))
}

fn setter(script: AcpFixtureScript, id: &str, value: &str) -> AcpFixtureScript {
    script.expect_exact_request(
        id,
        "session/set_config_option",
        json!({"sessionId":SESSION,"configId":id,"value":value}),
    )
}

struct Rig {
    _root: tempfile::TempDir,
    supervisor: ExternalProviderSupervisor,
    store: Arc<Mutex<ProviderOperationStore>>,
    target: SessionRef,
}

impl Rig {
    async fn open(resume: ProviderSessionResumeInputs, script: AcpFixtureScript) -> Self {
        Self::restore(resume, script, false).await
    }
    async fn restore(
        resume: ProviderSessionResumeInputs,
        script: AcpFixtureScript,
        keep_fast_off: bool,
    ) -> Self {
        let root = tempfile::tempdir().unwrap();
        let identity = crate::external_provider_supervisor::tests::binding();
        let target = SessionRef {
            endpoint: identity.endpoint.clone(),
            session_id: SessionId::try_from(SESSION.to_owned()).unwrap(),
        };
        let mut store = ProviderOperationStore::open(&root.path().join("choices.sqlite"))
            .await
            .unwrap();
        store
            .record_session(&ProviderSessionRecord {
                target: target.clone(),
                working_directory: root.path().display().to_string().try_into().unwrap(),
                requested_policy: ProviderRequestedPolicy {
                    access: RouterAccess::WriteRestricted,
                },
                created_by: target.clone().into(),
                approver: target.clone().into(),
                updated_at_ms: 0,
                resume,
                antigravity_account_id: None,
            })
            .await
            .unwrap();
        let store = Arc::new(Mutex::new(store));
        let (supervisor, _hub) = crate::provider_test_support::bind_scripted_provider(
            identity,
            script
                .record_diagnostics(root.path().join("wire.txt"))
                .launch(),
            store.clone(),
            Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
            Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        )
        .await
        .unwrap();
        let owner = supervisor.session_owner_for(&target).unwrap();
        if keep_fast_off {
            use provider_session_machines::session_owner::SessionOwnerCommand;
            use provider_session_machines::session_setting_machine::SettingApplication;
            owner
                .admit(SessionOwnerCommand::SeedKeepFastOff {
                    attempt: SettingApplication(uuid::Uuid::now_v7()),
                })
                .await
                .unwrap();
        }
        let loaded = owner
            .restore_for_delivery(uuid::Uuid::now_v7())
            .await
            .unwrap();
        assert!(
            matches!(loaded.reply, SessionOwnerReply::RestoreFinished(result)
                if matches!(result.disposition, RestoreDisposition::Restored { .. }))
        );
        Self {
            _root: root,
            supervisor,
            store,
            target,
        }
    }
    async fn saved(&self) -> ProviderSessionResumeInputs {
        self.store
            .lock()
            .await
            .session_record(&self.target)
            .await
            .unwrap()
            .unwrap()
            .resume
    }
    async fn change(
        &self,
        setting: ProviderSettingName,
        value: &str,
        intent: session_event_model::SettingApplicationIntent,
    ) {
        self.supervisor
            .apply_setting_command(
                ProviderSettingsSetRequest {
                    target: self.target.clone(),
                    actor: self.target.clone().into(),
                    setting,
                    value: value.into(),
                    full_access_approval_id: None,
                },
                intent,
                None,
            )
            .await
            .unwrap_or_else(|error| {
                panic!(
                    "setting {setting:?} {value}: {error:?}, script {:?}",
                    std::fs::read_to_string(self._root.path().join("wire.txt"))
                )
            });
    }
}

#[tokio::test]
async fn reload_reapplies_both_choices_on_the_wire_even_for_default_neon() {
    for model in [NEON, OTHER] {
        let script =
            setter(load_script(), "model", model).respond("model", catalogue(model, "high", "off"));
        let script = setter(script, "thought_level", "low")
            .respond("thought_level", catalogue(model, "low", "off"));
        let resume = ProviderSessionResumeInputs {
            requested_model: Some(model.into()),
            requested_effort: Some("low".into()),
            ..Default::default()
        };
        let rig = Rig::open(resume.clone(), script).await;
        let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
        let snapshot = owner.snapshots().borrow().clone();
        let effective = snapshot_settings(&snapshot);
        assert_eq!(effective.model.as_deref(), Some(model));
        assert_eq!(effective.effort.as_deref(), Some("low"));
        assert_eq!(rig.saved().await, resume);
        rig.supervisor.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn repeated_context_is_not_a_choice_and_a_changed_model_clears_stale_effort() {
    let script =
        setter(load_script(), "model", NEON).respond("model", catalogue(NEON, "high", "off"));
    let script = setter(script, "thought_level", "low")
        .respond("thought_level", catalogue(NEON, "low", "off"));
    let script = setter(script, "fast", "off").respond("fast", catalogue(NEON, "low", "off"));
    let script = setter(script, "model", OTHER).respond("model", catalogue(OTHER, "high", "on"));
    let script = setter(script, "fast", "off").respond("fast", catalogue(OTHER, "high", "off"));
    let rig = Rig::open(Default::default(), script).await;
    rig.change(ProviderSettingName::Model, NEON, TurnContext)
        .await;
    assert_eq!(rig.saved().await, ProviderSessionResumeInputs::default());
    rig.change(ProviderSettingName::Effort, "low", ExplicitChange)
        .await;
    assert_eq!(rig.saved().await.requested_effort.as_deref(), Some("low"));
    rig.change(ProviderSettingName::Fast, "off", ExplicitChange)
        .await;
    rig.change(ProviderSettingName::Model, OTHER, TurnContext)
        .await;
    let saved = rig.saved().await;
    assert_eq!(saved.requested_model.as_deref(), Some(OTHER));
    assert_eq!(saved.requested_effort, None);
    rig.supervisor.shutdown().await.unwrap();
    let script =
        setter(load_script(), "model", OTHER).respond("model", catalogue(OTHER, "high", "off"));
    let script = setter(script, "thought_level", "high")
        .respond("thought_level", catalogue(OTHER, "high", "off"));
    let next = Rig::open(saved, script).await;
    next.change(ProviderSettingName::Effort, "high", ExplicitChange)
        .await;
    assert_eq!(next.saved().await.requested_model.as_deref(), Some(OTHER));
    next.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn failed_saved_selections_preserve_evidence_and_still_accept_new_work() {
    for kind in [ProviderSettingKind::Model, ProviderSettingKind::Effort] {
        for cause in [
            ObservationCause::NotOffered,
            ObservationCause::Refused,
            ObservationCause::ReportedOther,
            ObservationCause::Unconfirmed,
        ] {
            let (id, value) = if kind == ProviderSettingKind::Model {
                ("model", OTHER)
            } else {
                ("thought_level", "low")
            };
            let wanted = if cause == ObservationCause::NotOffered {
                "missing"
            } else {
                value
            };
            let mut resume = ProviderSessionResumeInputs::default();
            if kind == ProviderSettingKind::Model {
                resume.requested_model = Some(wanted.into());
            } else {
                resume.requested_effort = Some(wanted.into());
            }
            let script = match cause {
                ObservationCause::NotOffered => load_script(),
                ObservationCause::Refused => {
                    setter(load_script(), id, value).respond_error(id, -32602)
                }
                ObservationCause::ReportedOther => {
                    setter(load_script(), id, value).respond(id, catalogue(NEON, "high", "off"))
                }
                ObservationCause::Unconfirmed => {
                    setter(load_script(), id, value).respond(id, json!({}))
                }
                ObservationCause::NotInSafeModes
                | ObservationCause::FellBack
                | ObservationCause::NoAnswer => {
                    panic!("unexpected scripted cause {cause:?}")
                }
            };
            let script =
                setter(script, "fast", "off").respond("fast", catalogue(NEON, "high", "off"));
            let rig = Rig::open(resume.clone(), script).await;
            let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
            let snapshot = owner.snapshots().borrow().clone();
            assert!(!snapshot.settings_block_input);
            let evidence = &snapshot.last_restore.as_ref().unwrap().observed[&kind];
            assert_eq!(evidence.cause, Some(cause));
            assert!(!matches!(evidence.value, ObservedSetting::Confirmed(_)));
            assert_eq!(rig.saved().await, resume);
            rig.change(ProviderSettingName::Fast, "off", ExplicitChange)
                .await;
            rig.supervisor.shutdown().await.unwrap();
        }
    }
}

#[tokio::test]
async fn model_switch_turns_fast_on_during_restore_and_the_last_setter_turns_it_off() {
    let script =
        setter(load_script(), "model", OTHER).respond("model", catalogue(OTHER, "high", "on"));
    let script = setter(script, "thought_level", "low")
        .respond("thought_level", catalogue(OTHER, "low", "on"));
    let script = setter(script, "fast", "off").respond("fast", catalogue(OTHER, "low", "off"));
    let rig = Rig::restore(
        ProviderSessionResumeInputs {
            requested_model: Some(OTHER.into()),
            requested_effort: Some("low".into()),
            ..Default::default()
        },
        script,
        true,
    )
    .await;
    let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
    let settings = snapshot_settings(&owner.snapshots().borrow());
    assert_eq!(settings.model.as_deref(), Some(OTHER));
    assert_eq!(settings.effort.as_deref(), Some("low"));
    assert_eq!(
        settings.fast,
        Some(provider_session_machines::FastObserved::Off)
    );
    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn model_waiter_leaving_during_save_does_not_cancel_the_fast_off_policy() {
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle,
        session_owner::{OwnerSetting, RunAttempt, SessionOwnerCommand},
        session_setting_machine::{SettingApplication, SettingValueId},
    };
    let script =
        setter(load_script(), "model", OTHER).respond("model", catalogue(OTHER, "high", "on"));
    let script = setter(script, "fast", "off").respond("fast", catalogue(OTHER, "high", "off"));
    let rig = Rig::restore(Default::default(), script, true).await;
    let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
    let mut snapshots = owner.snapshots();
    let SessionLifecycle::Live { generation } = snapshots.borrow().lifecycle else {
        panic!("expected a live run")
    };
    let operation = uuid::Uuid::now_v7();
    let setting = OwnerSetting {
        kind: ProviderSettingKind::Model,
        change: RunAttempt {
            generation,
            attempt: SettingApplication(operation),
        },
    };
    owner.expect_confirmed_setting(setting, OTHER.into());
    let hold = rig.store.lock().await;
    let waiter = owner.expect_work_settlement_for_test(operation);
    owner
        .admit(SessionOwnerCommand::Set {
            input: session_event_model::InputId::generate(),
            setting,
            value: SettingValueId(OTHER.into()),
            expected_model: None,
        })
        .await
        .unwrap();
    snapshots
        .wait_for(|snapshot| {
            snapshot.setting_in_progress
                && snapshot_settings(snapshot).model.as_deref() == Some(OTHER)
        })
        .await
        .unwrap();
    drop(waiter);
    drop(hold);
    let final_settings = snapshot_settings(
        &snapshots
            .wait_for(|snapshot| !snapshot.setting_in_progress)
            .await
            .unwrap(),
    );
    assert_eq!(
        final_settings.fast,
        Some(provider_session_machines::FastObserved::Off)
    );
    assert_eq!(rig.saved().await.requested_model.as_deref(), Some(OTHER));
    rig.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn fast_off_refusal_does_not_undo_the_confirmed_model() {
    let script =
        setter(load_script(), "model", OTHER).respond("model", catalogue(OTHER, "high", "on"));
    let script = setter(script, "fast", "off").respond_error("fast", -32602);
    let rig = Rig::restore(Default::default(), script, true).await;
    let failed = set(
        &rig.supervisor,
        ProviderSettingsSetRequest {
            target: rig.target.clone(),
            actor: rig.target.clone().into(),
            setting: ProviderSettingName::Model,
            value: OTHER.into(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::OwnerSocket,
    )
    .await
    .unwrap_err();
    assert_eq!(failed.kind, ProviderSettingsFailureKind::ProviderRejected);
    assert_eq!(failed.setting, Some(ProviderSettingName::Fast));
    assert_eq!(rig.saved().await.requested_model.as_deref(), Some(OTHER));
    rig.supervisor.shutdown().await.unwrap();
}
