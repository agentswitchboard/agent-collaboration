use super::*;

// Claude's plan -> default report from the live session log, shortened.
pub(super) fn mode_change(
    mut script: crate::provider_test_support::AcpFixtureScript,
    session: &str,
    reply_at: usize,
    reported_mode: &str,
    config_first: bool,
) -> crate::provider_test_support::AcpFixtureScript {
    script = script
        .respond(
            "load",
            json!({"configOptions":options("plan","sonnet","high")}),
        )
        .expect_request(
            "mode",
            "session/set_config_option",
            json!({"sessionId":session,"configId":"mode","value":"default"}),
        );
    let mut updates = [
        json!({"sessionUpdate":"current_mode_update","currentModeId":"default"}),
        json!({"sessionUpdate":"config_option_update","configOptions":options(reported_mode,"haiku","default")}),
    ];
    if config_first {
        updates.reverse();
    }
    for index in 0..=updates.len() {
        if index == reply_at {
            script = script.respond(
                "mode",
                json!({"configOptions":options("default","sonnet","high")}),
            );
        }
        if let Some(update) = updates.get(index) {
            script = script.send(json!({
                "jsonrpc":"2.0","method":"session/update",
                "params":{"sessionId":session,"update":update}
            }));
        }
    }
    script
}

#[tokio::test]
async fn claude_mode_answer_before_between_or_after_updates_keeps_the_agents_model() {
    for reply_at in 0..=2 {
        check_mode_change(reply_at, "default", "default").await;
        // A subsequent independent change of the same setting must also win.
        check_mode_change(
            reply_at,
            "plan",
            if reply_at == 2 { "default" } else { "plan" },
        )
        .await;
    }
}

async fn check_mode_change(reply_at: usize, reported_mode: &str, expected_mode: &str) {
    let fixture = settings_fixture(
        "claude-mode",
        Setter::Mode {
            reply_at,
            reported: reported_mode,
            config_first: false,
            restore: false,
        },
    )
    .await;
    let runtime = crate::provider_test_support::fixture_runtime_for(
        &fixture.supervisor,
        &fixture.target.endpoint,
    )
    .unwrap();
    // Let the notification reader report both frames before the setter
    // reply task can run, regardless of their order at the transport.
    let pause = runtime.pause_taken_reply();
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .unwrap();
    let mut seen = owner.snapshots();
    let human_id = message_board::HumanId::try_from("fixture-owner".to_owned()).unwrap();
    fixture.supervisor.set_owner_human_id(human_id.clone());
    let change = fixture.supervisor.change_client_setting(
        fixture.target.clone(),
        ProviderIdentity::Human { human_id },
        switchboard_session_payloads::session_client::ClientSetting::Mode,
        "default".to_owned(),
        None,
    );
    tokio::pin!(change);
    tokio::select! {
        result=&mut change=>panic!("setter ended before reply: {result:?}"),
        held=pause.reached=>held.unwrap(),
    }
    seen.wait_for(|s| {
        s.projection
            .settings
            .as_ref()
            .is_some_and(|v| v.model.as_deref() == Some("haiku"))
    })
    .await
    .unwrap();
    pause.release.send(()).unwrap();
    let result = change.await.unwrap();
    assert_eq!(
        result.model.as_deref(),
        Some("haiku"),
        "reply index {reply_at}"
    );
    assert_eq!(result.mode.as_deref(), Some(expected_mode));
    let saved = fixture
        .store
        .lock()
        .await
        .session_record(&fixture.target)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        saved.resume.requested_mode.as_deref(),
        Some("default"),
        "only the explicitly requested and confirmed mode can be saved at reply index {reply_at}"
    );
    assert_eq!(result.effort.as_deref(), Some("default"));
    let capabilities = fixture
        .supervisor
        .client_capabilities(fixture.record, true, true, true)
        .await
        .unwrap();
    assert_eq!(capabilities.current.model.as_deref(), Some("haiku"));
    assert_eq!(capabilities.current.mode.as_deref(), Some(expected_mode));
    assert_eq!(capabilities.current.effort.as_deref(), Some("default"));
    assert_eq!(
        latest_hub_model(&fixture.hub, fixture.board_session)
            .await
            .as_deref(),
        Some("haiku")
    );
    fixture.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_newer_value_while_the_hub_is_held_replaces_the_settings_reply() {
    use provider_session_machines::{
        provider_settings_catalog::ProviderSettingsUpdate,
        session_lifecycle_machine::SessionLifecycle, session_owner::OwnerEvent,
    };
    let fixture = scripted_settings_fixture("newer-model").await;
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .unwrap();
    let held = fixture
        .hub
        .hold_history_for_test(fixture.board_session.clone())
        .await;
    let mut seen = owner.snapshots();
    let change = set(
        &fixture.supervisor,
        ProviderSettingsSetRequest {
            target: fixture.target.clone(),
            actor: fixture.target.clone().into(),
            setting: ProviderSettingName::Model,
            value: "new".into(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::OwnerSocket,
    );
    tokio::pin!(change);
    tokio::select! {
        result = &mut change => panic!("hub is still held: {result:?}"),
        settled = seen.wait_for(|s| !s.setting_in_progress &&
            s.projection.settings.as_ref().is_some_and(|v| v.model.as_deref()==Some("new"))) => {settled.unwrap();}
    }
    tokio::select! {
        result = &mut change => panic!("hub is still held: {result:?}"),
        () = fixture.clock.not_due_check_now(ClockInstant::ZERO.after(SETTINGS_SYNC_WAIT)) => {}
    }
    let snapshot = seen.borrow().clone();
    let SessionLifecycle::Live { generation } = snapshot.lifecycle else {
        panic!("live owner")
    };
    let mut options = snapshot
        .settings_catalogue
        .as_ref()
        .unwrap()
        .config_options
        .clone();
    options[0].current_value = provider_session_machines::ProviderConfigValue::Select("old".into());
    owner
        .report_event(OwnerEvent::CatalogueObserved {
            run: generation,
            update: ProviderSettingsUpdate::Ordered {
                frame: snapshot.settings_catalogue.as_ref().unwrap().reported_at
                    [&provider_session_machines::ProviderSettingKind::Model]
                    + 1,
                update: Box::new(ProviderSettingsUpdate::ConfigOptions {
                    options,
                    model_reasoning: None,
                }),
            },
        })
        .unwrap();
    seen.wait_for(|s| {
        s.projection
            .settings
            .as_ref()
            .is_some_and(|v| v.model.as_deref() == Some("old"))
    })
    .await
    .unwrap();
    drop(held);
    let result = change.await.unwrap();
    assert_eq!(result.effective_settings.model.as_deref(), Some("old"));
    assert_eq!(
        latest_hub_model(&fixture.hub, fixture.board_session)
            .await
            .as_deref(),
        Some("old")
    );
    fixture.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn claude_restores_mode_and_keeps_haiku_in_every_frame_order() {
    for config_first in [false, true] {
        for reply_at in 0..=2 {
            let fixture = settings_fixture(
                "claude-restore",
                Setter::Mode {
                    reply_at,
                    reported: "plan",
                    config_first,
                    restore: true,
                },
            )
            .await;
            let expected = if config_first || reply_at == 2 {
                "default"
            } else {
                "plan"
            };
            let capabilities = fixture
                .supervisor
                .client_capabilities(fixture.record, true, true, true)
                .await
                .unwrap();
            assert_eq!(
                capabilities.current.mode.as_deref(),
                Some(expected),
                "config first {config_first}, answer {reply_at}"
            );
            assert_eq!(capabilities.current.model.as_deref(), Some("haiku"));
            assert_eq!(capabilities.current.effort.as_deref(), Some("default"));
            assert_eq!(
                latest_hub_model(&fixture.hub, fixture.board_session)
                    .await
                    .as_deref(),
                Some("haiku")
            );
            fixture.supervisor.shutdown().await.unwrap();
        }
    }
}

#[tokio::test]
async fn ending_the_run_while_the_hub_is_held_keeps_the_applied_settings() {
    use provider_session_machines::{
        session_lifecycle_machine::SessionLifecycle, session_owner::OwnerEvent,
    };
    let fixture = scripted_settings_fixture("end-while-waiting").await;
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .unwrap();
    let mut seen = owner.snapshots();
    let SessionLifecycle::Live { generation } = seen.borrow().lifecycle else {
        panic!("live owner")
    };
    let held = fixture
        .hub
        .hold_history_for_test(fixture.board_session.clone())
        .await;
    let change = set(
        &fixture.supervisor,
        ProviderSettingsSetRequest {
            target: fixture.target.clone(),
            actor: fixture.target.clone().into(),
            setting: ProviderSettingName::Model,
            value: "new".into(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::OwnerSocket,
    );
    tokio::pin!(change);
    tokio::select! {
        result=&mut change => panic!("still waiting for the Hub: {result:?}"),
        settled=seen.wait_for(|s| !s.setting_in_progress && s.effective_settings().model.as_deref()==Some("new")) => {settled.unwrap();}
    }
    tokio::select! {
        result=&mut change => panic!("still waiting for the Hub: {result:?}"),
        ()=fixture.clock.not_due_check_now(ClockInstant::ZERO.after(SETTINGS_SYNC_WAIT)) => {}
    }
    // Poll the blocked setter across an unrelated owner publication. Both
    // the outer budget and the Hub wait should retain their original timers.
    assert!(futures_util::poll!(&mut change).is_pending());
    let sync_waits = || {
        fixture
            .clock
            .active_waits()
            .into_iter()
            .filter(|wait| wait.deadline == ClockInstant::ZERO.after(SETTINGS_SYNC_WAIT))
            .map(|wait| wait.id)
            .collect::<Vec<_>>()
    };
    let before = sync_waits();
    assert!(before.len() >= 2);
    owner
        .report_event(OwnerEvent::ObservedActivity {
            run: generation,
            activity: provider_session_machines::session_owner::ObservedRunActivity::Running,
        })
        .unwrap();
    seen.wait_for(|s| s.unattributed_running).await.unwrap();
    assert!(futures_util::poll!(&mut change).is_pending());
    assert_eq!(sync_waits(), before);
    owner.report_event(OwnerEvent::RunLost(generation)).unwrap();
    seen.wait_for(|s| matches!(s.lifecycle, SessionLifecycle::NotLoaded { .. }))
        .await
        .unwrap();
    assert_eq!(
        change.await.unwrap().effective_settings.model.as_deref(),
        Some("new")
    );
    drop(held);
    fixture.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn a_lost_answer_releases_its_reports_at_the_wire_deadline_on_a_live_connection() {
    let fixture = settings_fixture("lost-answer", Setter::Lost).await;
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .unwrap();
    let runtime = crate::provider_test_support::fixture_runtime_for(
        &fixture.supervisor,
        &fixture.target.endpoint,
    )
    .unwrap();
    let mut seen = owner.snapshots();
    let change = set(
        &fixture.supervisor,
        ProviderSettingsSetRequest {
            target: fixture.target.clone(),
            actor: fixture.target.clone().into(),
            setting: ProviderSettingName::Model,
            value: "new".into(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::OwnerSocket,
    );
    tokio::pin!(change);
    tokio::select! {
        result=&mut change => panic!("still waiting for the setter: {result:?}"),
        marker=seen.wait_for(|s| s.effective_settings().mode.as_deref()==Some("plan")) => {marker.unwrap();}
    }
    assert_eq!(runtime.pending_settings(), Some(1));
    fixture.clock.advance(Duration::from_secs(30)).unwrap();
    assert_eq!(
        change.await.unwrap_err().kind,
        ProviderSettingsFailureKind::OutcomeUnknown
    );
    assert!(seen.borrow().settings_block_input);
    assert_eq!(runtime.pending_settings(), Some(0));
    fixture.supervisor.shutdown().await.unwrap();
}

fn options(mode: &str, model: &str, effort: &str) -> serde_json::Value {
    json!([
        {"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":mode,
         "options":[{"value":"plan","name":"Plan"},{"value":"default","name":"Manual"}]},
        {"id":"model","name":"Model","category":"model","type":"select","currentValue":model,
         "options":[{"value":"sonnet","name":"Sonnet"},{"value":"haiku","name":"Haiku"}]},
        {"id":"effort","name":"Effort","category":"thought_level","type":"select","currentValue":effort,
         "options":[{"value":"high","name":"High"},{"value":"default","name":"Default"}]}
    ])
}

#[tokio::test]
async fn model_restore_keeps_interleaved_effort_before_reapplying_mode() {
    let id = "reopen-settings";
    let session = StoredSession::new(id, ProviderKind::ClaudeCode, Some("default")).await;
    let mut store = ProviderOperationStore::open(&session.root.path().join("operations.sqlite"))
        .await
        .unwrap();
    let mut record = store
        .session_record(&session.target)
        .await
        .unwrap()
        .unwrap();
    record.resume.requested_model = Some("haiku".into());
    record.resume.requested_effort = Some("default".into());
    store.record_session(&record).await.unwrap();
    drop(store);

    // The notification already satisfies effort. An older companion in the
    // model reply must not cause another effort write before the mode setter.
    let script = crate::provider_test_support::AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion":1}))
        .respond("init", json!({"protocolVersion":1,"agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}}))
        .expect_request("load", "session/load", json!({"sessionId":id}))
        .respond("load", json!({"configOptions":options("plan","sonnet","high")}))
        .expect_request("model","session/set_config_option",json!({"sessionId":id,"configId":"model","value":"haiku"}))
        .send(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":id,
            "update":{"sessionUpdate":"config_option_update","configOptions":options("plan","sonnet","default")}
        }}))
        .respond("model",json!({"configOptions":options("plan","haiku","high")}))
        .expect_request("mode","session/set_config_option",json!({"sessionId":id,"configId":"mode","value":"default"}))
        .respond("mode",json!({"configOptions":options("default","haiku","default")}));
    let fixture = session
        .connect(script, Arc::new(acp_provider_adapters::StandardAcpBehavior))
        .await;
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .unwrap();
    let snapshot = owner.snapshots().borrow().clone();
    let current = snapshot.effective_settings();
    assert_eq!(current.model.as_deref(), Some("haiku"));
    assert_eq!(current.effort.as_deref(), Some("default"));
    assert_eq!(current.mode.as_deref(), Some("default"));
    let frames = &snapshot.settings_catalogue.as_ref().unwrap().reported_at;
    use provider_session_machines::ProviderSettingKind::{Effort, Mode, Model};
    assert!(frames[&Effort] < frames[&Model] && frames[&Model] < frames[&Mode]);
    assert_eq!(
        latest_hub_model(&fixture.hub, fixture.board_session)
            .await
            .as_deref(),
        Some("haiku")
    );
    fixture.supervisor.shutdown().await.unwrap();
}
