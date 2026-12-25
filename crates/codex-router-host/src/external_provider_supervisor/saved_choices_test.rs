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
    load_with_catalogue(catalogue(NEON, "high", "off"))
}

fn load_with_catalogue(initial: Value) -> AcpFixtureScript {
    AcpFixtureScript::new()
        .expect_request("init","initialize",json!({"protocolVersion":1}))
        .respond("init",json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}}))
        .expect_request("load","session/load",json!({"sessionId":SESSION}))
        .respond("load",initial)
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
    clock: Arc<ManualClock>,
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
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let (supervisor, _hub) = crate::provider_test_support::bind_scripted_provider(
            identity,
            script
                .record_diagnostics(root.path().join("wire.txt"))
                .launch(),
            store.clone(),
            Arc::new(acp_provider_adapters::AntigravityAcpBehavior),
            clock.clone(),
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
            clock,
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
            let missing = &snapshot.not_restored[&kind];
            assert_eq!(missing.wanted.0, wanted);
            assert_eq!(missing.cause, cause);
            if cause == ObservationCause::Unconfirmed {
                assert_eq!(evidence.value, ObservedSetting::Unknown);
            } else {
                let running = if kind == ProviderSettingKind::Model {
                    NEON
                } else {
                    "high"
                };
                assert!(
                    matches!(&evidence.value,ObservedSetting::Confirmed(current) if current.0==running)
                );
            }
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

const NOT_SAVED: &str = "the agent applied the setting, but it cannot be saved: this Mac has no saved record of the session. The earlier value returns at the next load";
const UNCONFIRMED: &str = "the agent applied the setting, and the save is not finished yet. The Router goes on with it. You do not need to repeat it. If the Router is killed before that, the earlier value returns at the next load";

fn mode_catalogue(mode: &str) -> Value {
    json!({"configOptions":[{
        "id":"mode","name":"Mode","category":"mode","type":"select","currentValue":mode,
        "options":[{"value":"ask","name":"Ask"},{"value":"plan","name":"Plan"}]
    }]})
}

impl Rig {
    fn request(&self, setting: ProviderSettingName, value: &str) -> ProviderSettingsSetRequest {
        ProviderSettingsSetRequest {
            target: self.target.clone(),
            actor: self.target.clone().into(),
            setting,
            value: value.into(),
            full_access_approval_id: None,
        }
    }

    async fn reopen_choices(&self) -> ProviderSessionResumeInputs {
        self.supervisor.shutdown().await.unwrap();
        let mut reopened = ProviderOperationStore::open(&self._root.path().join("choices.sqlite"))
            .await
            .unwrap();
        reopened
            .session_record(&self.target)
            .await
            .unwrap()
            .unwrap()
            .resume
    }

    async fn refuse_choice_writes(&self) -> sqlx::SqliteConnection {
        use sqlx::Connection as _;
        let mut db = sqlx::SqliteConnection::connect_with(
            &sqlx::sqlite::SqliteConnectOptions::new()
                .filename(self._root.path().join("choices.sqlite")),
        )
        .await
        .unwrap();
        // A skipped update affects zero rows, which the real writer reports as NotFound.
        sqlx::query("CREATE TRIGGER refuse_choice BEFORE UPDATE OF requested_mode,requested_model,requested_effort
            ON provider_session_records BEGIN SELECT RAISE(IGNORE); END")
            .execute(&mut db).await.unwrap();
        db
    }
}

fn assert_unsaved(
    failure: ProviderSettingsFailure,
    request: &ProviderSettingsSetRequest,
    message: &str,
) {
    assert_eq!(failure.kind, ProviderSettingsFailureKind::Unavailable);
    assert_eq!(
        failure.stage,
        Some(ConversationOperationFailureStage::Settlement)
    );
    assert_eq!(failure.target.as_ref(), Some(&request.target));
    assert_eq!(failure.setting, Some(request.setting));
    assert_eq!(failure.value.as_ref(), Some(&request.value));
    assert_eq!(failure.message, message);
}

#[tokio::test]
async fn refused_choice_write_reports_applied_and_a_repeat_survives_reopen() {
    use ProviderSettingName::{Effort, Mode, Model};
    for (name, kind, id, value, initial, applied) in [
        (
            Mode,
            ProviderSettingKind::Mode,
            "mode",
            "plan",
            mode_catalogue("ask"),
            mode_catalogue("plan"),
        ),
        (
            Model,
            ProviderSettingKind::Model,
            "model",
            OTHER,
            catalogue(NEON, "high", "off"),
            catalogue(OTHER, "high", "off"),
        ),
        (
            Effort,
            ProviderSettingKind::Effort,
            "thought_level",
            "low",
            catalogue(NEON, "high", "off"),
            catalogue(NEON, "low", "off"),
        ),
    ] {
        let script = setter(load_with_catalogue(initial), id, value).respond(id, applied.clone());
        let script = setter(script, id, value).respond(id, applied);
        let rig = Rig::open(Default::default(), script).await;
        let mut db = rig.refuse_choice_writes().await;
        let request = rig.request(name, value);
        let failure = set(
            &rig.supervisor,
            request.clone(),
            SettingsTransportAuthority::OwnerSocket,
        )
        .await
        .unwrap_err();
        assert_unsaved(failure, &request, NOT_SAVED);
        let owner = rig.supervisor.session_owner_for(&rig.target).unwrap();
        let snapshot = owner.snapshots().borrow().clone();
        assert!(
            matches!(&snapshot.settings[&kind].value,ObservedSetting::Confirmed(current) if current.0==value)
        );
        assert_eq!(rig.saved().await, ProviderSessionResumeInputs::default());
        sqlx::query("DROP TRIGGER refuse_choice")
            .execute(&mut db)
            .await
            .unwrap();
        drop(db);
        let intent = if name == Mode {
            ExplicitChange
        } else {
            TurnContext
        };
        rig.change(name, value, intent).await;
        let reopened = rig.reopen_choices().await;
        let choice = match name {
            Mode => reopened.requested_mode,
            Model => reopened.requested_model,
            Effort => reopened.requested_effort,
            ProviderSettingName::Fast => panic!("Fast is not a saved choice"),
        };
        assert_eq!(choice.as_deref(), Some(value));
    }
}

#[tokio::test]
async fn mode_save_deadline_is_unconfirmed_even_when_the_late_write_commits() {
    use switchboard_harness_controller::session_store_lane::STORE_WAIT;
    let script = setter(load_with_catalogue(mode_catalogue("ask")), "mode", "plan")
        .respond("mode", mode_catalogue("plan"));
    let rig = Rig::open(Default::default(), script).await;
    let (entered, release) = rig
        .supervisor
        .pause_explicit_mode_record_of(&rig.target, "plan");
    let request = rig.request(ProviderSettingName::Mode, "plan");
    let change = set(
        &rig.supervisor,
        request.clone(),
        SettingsTransportAuthority::OwnerSocket,
    );
    tokio::pin!(change);
    tokio::select! {
        held=entered=>held.unwrap(),
        result=&mut change=>panic!("settled before store pause: {result:?}"),
    }
    rig.clock.advance(STORE_WAIT).unwrap();
    let failure = change.await.unwrap_err();
    assert_unsaved(failure, &request, UNCONFIRMED);
    assert_eq!(rig.saved().await.requested_mode, None);
    let mut commits = rig.store.lock().await.subscribe_commits();
    release.send(()).unwrap();
    commits.changed().await.expect("held write committed");
    assert_eq!(
        rig.reopen_choices().await.requested_mode.as_deref(),
        Some("plan")
    );
}

#[tokio::test]
async fn fast_refusal_keeps_priority_and_reports_the_model_save_failure() {
    let script =
        setter(load_script(), "model", OTHER).respond("model", catalogue(OTHER, "high", "on"));
    let script = setter(script, "fast", "off").respond_error("fast", -32602);
    let rig = Rig::restore(Default::default(), script, true).await;
    let _db = rig.refuse_choice_writes().await;
    let failure = set(
        &rig.supervisor,
        rig.request(ProviderSettingName::Model, OTHER),
        SettingsTransportAuthority::OwnerSocket,
    )
    .await
    .unwrap_err();
    assert_eq!(failure.kind, ProviderSettingsFailureKind::ProviderRejected);
    assert_eq!(failure.setting, Some(ProviderSettingName::Fast));
    assert_eq!(failure.value.as_deref(), Some("off"));
    assert_eq!(
        failure.message,
        format!("the provider refused fast off after the model change. {NOT_SAVED}")
    );
    assert_eq!(rig.saved().await.requested_model, None);
    rig.supervisor.shutdown().await.unwrap();
}

#[path = "choice_lane_test.rs"]
mod choice_lane;

#[path = "choice_reload_test.rs"]
mod choice_reload;
