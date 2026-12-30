//! Owner evidence names the speed. The session log keeps the provider's value.
use super::*;
use crate::provider_test_support::AcpFixtureScript;
use collaboration_protocol::FastState;
use provider_session_machines::{
    FastObserved, ProviderConfigValue,
    ProviderSettingKind::Fast,
    session_owner::{ObservedSetting, SessionSnapshot},
    session_setting_machine::{SettingValueId, UnresolvedCause},
};
use serde_json::Value;
use session_event_model::ConfigValueState;

const SESSION: &str = "fast-evidence";

#[derive(Clone, Copy, Debug)]
enum FastOption {
    Select {
        enabled: &'static str,
        disabled: &'static str,
    },
    Boolean,
}

const OPTIONS: [FastOption; 3] = [
    FastOption::Select {
        enabled: "true",
        disabled: "false",
    },
    FastOption::Select {
        enabled: "fast",
        disabled: "standard",
    },
    FastOption::Boolean,
];

impl FastOption {
    fn value(self, on: bool) -> Value {
        match self {
            Self::Select { enabled, disabled } => json!(if on { enabled } else { disabled }),
            Self::Boolean => json!(on),
        }
    }

    fn catalogue(self, on: bool) -> Value {
        let mut option = json!({"id":"fast","name":"Fast","category":"model_config",
            "type":"boolean","currentValue":self.value(on)});
        if let Self::Select { enabled, disabled } = self {
            option["type"] = json!("select");
            option["options"] =
                json!([{"value":enabled,"name":"Fast"},{"value":disabled,"name":"Standard"}]);
        }
        json!({"configOptions":[option]})
    }

    fn load(self, on: bool) -> AcpFixtureScript {
        AcpFixtureScript::new()
            .expect_request("init", "initialize", json!({"protocolVersion":1}))
            .respond(
                "init",
                json!({"protocolVersion":1,
            "agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}}}),
            )
            .expect_request("load", "session/load", json!({"sessionId":SESSION}))
            .respond("load", self.catalogue(on))
    }

    fn change(self, script: AcpFixtureScript, requested: bool, reported: bool) -> AcpFixtureScript {
        script
            .expect_request(
                "speed",
                "session/set_config_option",
                json!({"sessionId":SESSION,"configId":"fast","value":self.value(requested)}),
            )
            .respond("speed", self.catalogue(reported))
    }

    fn assert_report(self, snapshot: &SessionSnapshot, on: bool, late: bool) {
        let name = if on { "on" } else { "off" };
        let speed = if on {
            FastObserved::On
        } else {
            FastObserved::Off
        };
        let value = SettingValueId(name.into());
        let evidence = if late {
            ObservedSetting::LastConfirmed(value)
        } else {
            ObservedSetting::Confirmed(value)
        };
        assert_eq!(snapshot.settings[&Fast].value, evidence, "{self:?}");
        assert_eq!(snapshot.last_known_settings().fast, Some(speed));
        assert_eq!(snapshot.effective_settings().fast, (!late).then_some(speed));
        let catalogue = snapshot.settings_catalogue.as_ref().unwrap();
        let wire = match self {
            Self::Boolean => ProviderConfigValue::Boolean(on),
            Self::Select { enabled, disabled } => {
                ProviderConfigValue::Select(if on { enabled } else { disabled }.into())
            }
        };
        assert_eq!(catalogue.config_option(Fast).unwrap().current_value, wire);
        let config = &snapshot.projection.settings.as_ref().unwrap().config;
        assert_eq!(
            config
                .iter()
                .find(|option| option.id == "fast")
                .unwrap()
                .value,
            match wire {
                ProviderConfigValue::Select(id) => ConfigValueState::Select(id),
                ProviderConfigValue::Boolean(value) => ConfigValueState::Boolean(value),
            }
        );
    }
}

async fn change_fast(
    fixture: &SettingsFixture,
    value: &str,
) -> Result<FastState, ProviderSettingsFailureKind> {
    set(
        &fixture.supervisor,
        ProviderSettingsSetRequest {
            target: fixture.target.clone(),
            actor: fixture.target.clone().into(),
            setting: ProviderSettingName::Fast,
            value: value.into(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::OwnerSocket,
    )
    .await
    .map(|reply| reply.effective_settings.fast.unwrap())
    .map_err(|error| error.kind)
}

#[tokio::test]
async fn fast_change_refusal_and_restart_report_the_same_speed_for_all_option_shapes() {
    for option in OPTIONS {
        let session = StoredSession::new(SESSION, ProviderKind::ClaudeCode, None).await;
        let script = option.change(option.load(true), false, false);
        let script = option.change(script, true, false);
        let first = session
            .connect(script, Arc::new(acp_provider_adapters::StandardAcpBehavior))
            .await;
        let owner = first.supervisor.session_owner_for(&first.target).unwrap();
        let snapshots = owner.snapshots();
        option.assert_report(&snapshots.borrow(), true, false);
        assert_eq!(change_fast(&first, "off").await, Ok(FastState::Off));
        option.assert_report(&snapshots.borrow(), false, false);
        let wanted = match option {
            FastOption::Boolean => "on",
            FastOption::Select { enabled, .. } => enabled,
        };
        assert_eq!(
            change_fast(&first, wanted).await,
            Err(ProviderSettingsFailureKind::ProviderRejected)
        );
        option.assert_report(&snapshots.borrow(), false, false);
        let hold = snapshots.borrow().unresolved_settings[&Fast].clone();
        assert_eq!(hold.cause, UnresolvedCause::DefiniteFailure);
        assert_eq!(hold.observed.0, "off");
        first.supervisor.shutdown().await.unwrap();

        let second = session
            .connect(
                option.load(false),
                Arc::new(acp_provider_adapters::StandardAcpBehavior),
            )
            .await;
        let restored = second.supervisor.session_owner_for(&second.target).unwrap();
        let snapshot = restored.snapshots().borrow().clone();
        option.assert_report(&snapshot, false, false);
        assert_eq!(
            snapshot.last_restore.unwrap().observed[&Fast].value,
            ObservedSetting::Confirmed(SettingValueId("off".into()))
        );
        second.supervisor.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn late_fast_answer_refreshes_the_speed_without_lifting_the_hold() {
    for option in OPTIONS {
        let session = StoredSession::new(SESSION, ProviderKind::ClaudeCode, None).await;
        let script = option.change(option.load(true), false, false);
        let fixture = session
            .connect(script, Arc::new(acp_provider_adapters::StandardAcpBehavior))
            .await;
        let runtime = crate::provider_test_support::fixture_runtime_for(
            &fixture.supervisor,
            &fixture.target.endpoint,
        )
        .unwrap();
        let owner = fixture
            .supervisor
            .session_owner_for(&fixture.target)
            .unwrap();
        let mut seen = owner.snapshots();
        let pause = runtime.pause_taken_reply();
        let change = change_fast(&fixture, "off");
        tokio::pin!(change);
        tokio::select! {
            result=&mut change=>panic!("reply was held: {result:?}"),
            reached=pause.reached=>reached.unwrap(),
        }
        seen.wait_for(|s| s.in_flight_settings.contains_key(&Fast))
            .await
            .unwrap();
        assert_eq!(
            seen.borrow().last_known_settings().fast,
            Some(FastObserved::On)
        );
        assert!(
            seen.borrow().in_flight_settings[&Fast]
                .observed
                .0
                .is_empty()
        );
        fixture.clock.advance(Duration::from_secs(30)).unwrap();
        assert_eq!(
            change.await,
            Err(ProviderSettingsFailureKind::OutcomeUnknown)
        );
        assert!(seen.borrow().settings_block_input);
        pause.release.send(()).unwrap();
        seen.wait_for(|s| {
            s.settings_catalogue
                .as_ref()
                .is_some_and(|c| c.fast_observed() == FastObserved::Off)
        })
        .await
        .unwrap();
        let snapshot = seen.borrow().clone();
        option.assert_report(&snapshot, false, true);
        // The wire deadline retired the frame capture. The unnumbered
        // reply updates the display but cannot become recovery evidence.
        assert!(snapshot.unresolved_settings[&Fast].observed.0.is_empty());
        assert!(snapshot.settings_block_input);
        fixture.supervisor.shutdown().await.unwrap();
    }
}

async fn published_settings_bytes(fixture: &SettingsFixture) -> Vec<u8> {
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .unwrap();
    let settings = owner
        .snapshots()
        .borrow()
        .projection
        .settings
        .clone()
        .unwrap();
    assert!(
        fixture
            .hub
            .wait_for_applied_settings(&fixture.board_session, &settings)
            .await
    );
    let attachment = fixture
        .hub
        .attach_loaded_live(&fixture.board_session)
        .await
        .unwrap();
    attachment
        .snapshot
        .iter()
        .rev()
        .find_map(|fact| match &fact.event {
            SessionEvent::SettingsChanged { settings } => {
                Some(serde_json::to_vec(settings).unwrap())
            }
            _ => None,
        })
        .expect("published settings")
}

#[tokio::test]
async fn published_fast_bytes_match_main_before_and_after_refusal() {
    // Main (03563fe64) publishes the provider value, including its JSON type.
    // Pin literal bytes independently of the candidate's settings serializer.
    for (option, on, json_value) in [
        (OPTIONS[0], true, r#""true""#),
        (OPTIONS[0], false, r#""false""#),
        (OPTIONS[1], true, r#""fast""#),
        (OPTIONS[1], false, r#""standard""#),
        (FastOption::Boolean, true, "true"),
        (FastOption::Boolean, false, "false"),
    ] {
        let session = StoredSession::new(SESSION, ProviderKind::ClaudeCode, None).await;
        let mut refused = option.catalogue(on);
        // A changed companion proves the second read saw the refusal's own publication.
        refused["configOptions"]
            .as_array_mut()
            .unwrap()
            .push(json!({
                "id":"context","name":"Context","category":"model_config","type":"select",
                "currentValue":"large","options":[{"value":"large","name":"Large"}]
            }));
        let script = option
            .load(on)
            .expect_request(
                "refused",
                "session/set_config_option",
                json!({"sessionId":SESSION,"configId":"fast","value":option.value(!on)}),
            )
            .respond("refused", refused);
        let fixture = session
            .connect(script, Arc::new(acp_provider_adapters::StandardAcpBehavior))
            .await;
        let prefix = r#"{"mode":null,"model":null,"effort":null,"config":[{"id":"fast","value":"#;
        assert_eq!(
            published_settings_bytes(&fixture).await,
            [prefix, json_value, "}]}"].concat().as_bytes()
        );
        let wanted = match (on, option) {
            (true, _) => "off",
            (false, FastOption::Boolean) => "on",
            (false, FastOption::Select { enabled, .. }) => enabled,
        };
        assert_eq!(
            change_fast(&fixture, wanted).await,
            Err(ProviderSettingsFailureKind::ProviderRejected)
        );
        let suffix = r#"},{"id":"context","value":"large"}]}"#;
        assert_eq!(
            published_settings_bytes(&fixture).await,
            [prefix, json_value, suffix].concat().as_bytes()
        );
        let owner = fixture
            .supervisor
            .session_owner_for(&fixture.target)
            .unwrap();
        let snapshot = owner.snapshots().borrow().clone();
        option.assert_report(&snapshot, on, false);
        assert_eq!(
            snapshot.unresolved_settings[&Fast].observed.0,
            if on { "on" } else { "off" }
        );
        fixture.supervisor.shutdown().await.unwrap();
    }
}
