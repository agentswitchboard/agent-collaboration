//! A setter answer acknowledges a request. Independent reports describe what is live.
use super::*;
use crate::provider_test_support::AcpFixtureScript;
use acp_provider_adapters::{
    AntigravityAcpBehavior, ClaudeAcpBehavior, ClaudeSkillSource, CursorAcpBehavior,
};

const SESSION: &str = "mode-authority";

#[derive(Clone, Copy, Debug)]
struct Modes {
    provider: ProviderKind,
    requested: &'static str,
    wider: &'static str,
}

const CLAUDE: Modes = Modes {
    provider: ProviderKind::ClaudeCode,
    requested: "default",
    wider: "bypassPermissions",
};
const PROVIDERS: [Modes; 3] = [
    CLAUDE,
    Modes {
        provider: ProviderKind::Cursor,
        requested: "ask",
        wider: "agent",
    },
    Modes {
        provider: ProviderKind::Antigravity,
        requested: "default",
        wider: "accept-edits",
    },
];

impl Modes {
    fn behavior(self) -> Arc<dyn acp_client_runtime::ProviderBehavior> {
        match self.provider {
            ProviderKind::ClaudeCode => {
                Arc::new(ClaudeAcpBehavior::new(ClaudeSkillSource::Annotated))
            }
            ProviderKind::Cursor => Arc::new(CursorAcpBehavior),
            ProviderKind::Antigravity => Arc::new(AntigravityAcpBehavior),
        }
    }

    fn options(self, mode: &str) -> serde_json::Value {
        json!([{"id":"mode","name":"Mode","category":"mode","type":"select","currentValue":mode,
            "options":[{"value":"plan","name":"Plan"},{"value":self.requested,"name":"Ask"},{"value":self.wider,"name":"Wide"}]}])
    }

    fn opening(self, mode: &str) -> AcpFixtureScript {
        let mut init = json!({"protocolVersion":1,
            "agentCapabilities":{"loadSession":true,"mcpCapabilities":{"http":true}},
            "agentInfo":{"name":"mode-fixture","version":"1"}});
        if self.provider == ProviderKind::Cursor {
            init["authMethods"] = json!([{"id":"cursor_login","name":"Cursor Login"}]);
        }
        let mut script = AcpFixtureScript::new()
            .expect_request("init", "initialize", json!({"protocolVersion":1}))
            .respond("init", init);
        if self.provider == ProviderKind::Cursor {
            script = script
                .expect_request("auth", "authenticate", json!({"methodId":"cursor_login"}))
                .respond("auth", json!({}))
                .expect_request("models", "cursor/list_available_models", json!({}))
                .respond("models", json!({"models":[]}));
        }
        script
            .expect_request("load", "session/load", json!({"sessionId":SESSION}))
            .respond("load", json!({"configOptions":self.options(mode)}))
    }

    fn expect_change(self, script: AcpFixtureScript) -> AcpFixtureScript {
        script.expect_request(
            "mode",
            "session/set_config_option",
            json!({
                "sessionId":SESSION,"configId":"mode","value":self.requested
            }),
        )
    }

    fn change_with_reports(self, reply_at: usize, config_first: bool) -> AcpFixtureScript {
        let mut script = self.expect_change(self.opening("plan"));
        let mut updates = [
            json!({"sessionUpdate":"current_mode_update","currentModeId":self.wider}),
            json!({"sessionUpdate":"config_option_update","configOptions":self.options(self.wider)}),
        ];
        if config_first {
            updates.reverse();
        }
        for index in 0..=updates.len() {
            if index == reply_at {
                script = script.respond(
                    "mode",
                    json!({"configOptions":self.options(self.requested)}),
                );
            }
            if let Some(update) = updates.get(index) {
                script = script.send(json!({"jsonrpc":"2.0","method":"session/update",
                    "params":{"sessionId":SESSION,"update":update}}));
            }
        }
        script
    }
}

async fn saved_mode(fixture: &SettingsFixture) -> Option<String> {
    fixture
        .store
        .lock()
        .await
        .session_record(&fixture.target)
        .await
        .unwrap()
        .unwrap()
        .resume
        .requested_mode
}

async fn change(
    fixture: &SettingsFixture,
    mode: &str,
) -> Result<ProviderSettingsResult, Box<ProviderSettingsFailure>> {
    set(
        &fixture.supervisor,
        ProviderSettingsSetRequest {
            target: fixture.target.clone(),
            actor: fixture.target.clone().into(),
            setting: ProviderSettingName::Mode,
            value: mode.into(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::ModelTcp,
    )
    .await
    .map_err(Box::new)
}

async fn check_order(modes: Modes, reply_at: usize, config_first: bool) {
    let session = StoredSession::new(SESSION, modes.provider, Some("plan")).await;
    let first = session
        .connect(
            modes.change_with_reports(reply_at, config_first),
            modes.behavior(),
        )
        .await;
    let owner = first.supervisor.session_owner_for(&first.target).unwrap();
    let mut snapshots = owner.snapshots();
    let runtime = crate::provider_test_support::fixture_runtime_for(
        &first.supervisor,
        &first.target.endpoint,
    )
    .unwrap();
    let pause = runtime.pause_taken_reply();
    let pending = change(&first, modes.requested);
    tokio::pin!(pending);
    tokio::select! {
        result=&mut pending=>panic!("setter settled before the barrier: {result:?}"),
        held=pause.reached=>held.unwrap(),
    }
    // Both notifications must reach the owner before it processes the answer.
    snapshots
        .wait_for(|s| {
            s.settings_catalogue.as_ref().is_some_and(|catalogue| {
                catalogue.reported_at.get(&ProviderSettingKind::Mode)
                    == Some(&(if reply_at == 2 { 2 } else { 3 }))
            })
        })
        .await
        .unwrap();
    pause.release.send(()).unwrap();
    let applied = pending.await.unwrap();
    let current = if reply_at == 2 {
        modes.requested
    } else {
        modes.wider
    };
    assert_eq!(applied.effective_settings.mode.as_deref(), Some(current));
    assert_eq!(
        snapshots.borrow().effective_settings().mode.as_deref(),
        Some(current)
    );
    assert_eq!(
        saved_mode(&first).await.as_deref(),
        Some(modes.requested),
        "{modes:?}, reply {reply_at}, config first {config_first}"
    );
    first.supervisor.shutdown().await.unwrap();

    // A new binding reads the same file. The agent starts back in Plan.
    // Its script requires exactly the requested value on the restore wire.
    let second = session
        .connect(
            modes.change_with_reports(reply_at, config_first),
            modes.behavior(),
        )
        .await;
    let restored = second.supervisor.session_owner_for(&second.target).unwrap();
    let mut snapshots = restored.snapshots();
    snapshots
        .wait_for(|s| {
            s.settings_catalogue.as_ref().is_some_and(|catalogue| {
                catalogue.reported_at.get(&ProviderSettingKind::Mode) == Some(&3)
            })
        })
        .await
        .unwrap();
    assert_eq!(
        snapshots.borrow().effective_settings().mode.as_deref(),
        Some(current)
    );
    assert_eq!(saved_mode(&second).await.as_deref(), Some(modes.requested));
    second.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn wider_agent_reports_do_not_become_requested_modes_in_any_frame_order() {
    for modes in PROVIDERS {
        for config_first in [false, true] {
            for reply_at in 0..=2 {
                check_order(modes, reply_at, config_first).await;
            }
        }
    }
}

#[tokio::test]
async fn different_mode_in_the_answer_keeps_the_prior_request() {
    for modes in PROVIDERS {
        let session = StoredSession::new(SESSION, modes.provider, Some("plan")).await;
        let script = modes
            .expect_change(modes.opening("plan"))
            .respond("mode", json!({"configOptions":modes.options(modes.wider)}));
        let fixture = session.connect(script, modes.behavior()).await;
        assert_eq!(
            change(&fixture, modes.requested).await.unwrap_err().kind,
            ProviderSettingsFailureKind::ProviderRejected
        );
        assert_eq!(saved_mode(&fixture).await.as_deref(), Some("plan"));
        let owner = fixture
            .supervisor
            .session_owner_for(&fixture.target)
            .unwrap();
        assert_eq!(
            owner
                .snapshots()
                .borrow()
                .effective_settings()
                .mode
                .as_deref(),
            Some(modes.wider)
        );
        fixture.supervisor.shutdown().await.unwrap();
    }
}

#[tokio::test]
async fn full_access_mode_written_by_0_1_274_is_restored_from_a_filled_store() {
    use sqlx::{Connection, SqliteConnection, migrate::Migrator, sqlite::SqliteConnectOptions};

    let session = StoredSession::empty(SESSION, CLAUDE.provider);
    let path = session.root.path().join("operations.sqlite");
    let mut db = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(&path)
            .create_if_missing(true)
            .pragma("auto_vacuum", "INCREMENTAL"),
    )
    .await
    .unwrap();
    // 709421685 (0.1.274) shipped these twelve migrations. Seed the
    // released row layout before the candidate opens or reads this file.
    let migrations = sqlx::migrate!("../switchboard-session-store/migrations")
        .iter()
        .filter(|m| m.version <= 202612260001)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(migrations.len(), 12);
    Migrator::with_migrations(migrations)
        .run(&mut db)
        .await
        .unwrap();
    sqlx::query(
        r#"INSERT INTO provider_session_records (
        target_service_id, target_endpoint_id, target_session_id, working_directory,
        requested_policy_json, created_by_json, approver_json, updated_at_ms, requested_mode
    ) VALUES (?, 'claude-local', ?, ?, '{"access":"write-restricted"}',
        '{"humanId":"creator"}', '{"humanId":"approver"}', 1798027200000, 'bypassPermissions')"#,
    )
    .bind(String::from(session.target.endpoint.service_id.clone()))
    .bind(SESSION)
    .bind(session.root.path().display().to_string())
    .execute(&mut db)
    .await
    .unwrap();
    db.close().await.unwrap();

    let script = CLAUDE
        .opening("plan")
        .expect_request(
            "restore",
            "session/set_config_option",
            json!({"sessionId":SESSION,"configId":"mode","value":CLAUDE.wider}),
        )
        .respond(
            "restore",
            json!({"configOptions":CLAUDE.options(CLAUDE.wider)}),
        );
    let script = CLAUDE.expect_change(script).respond(
        "mode",
        json!({"configOptions":CLAUDE.options(CLAUDE.requested)}),
    );
    let fixture = session.connect(script, CLAUDE.behavior()).await;
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .unwrap();
    assert_eq!(
        owner
            .snapshots()
            .borrow()
            .effective_settings()
            .mode
            .as_deref(),
        Some(CLAUDE.wider)
    );
    assert_eq!(saved_mode(&fixture).await.as_deref(), Some(CLAUDE.wider));
    assert_eq!(
        change(&fixture, CLAUDE.wider).await.unwrap_err().kind,
        ProviderSettingsFailureKind::WrongActor
    );
    let result = change(&fixture, CLAUDE.requested).await.unwrap();
    assert_eq!(
        result.effective_settings.mode.as_deref(),
        Some(CLAUDE.requested)
    );
    assert_eq!(
        saved_mode(&fixture).await.as_deref(),
        Some(CLAUDE.requested)
    );
    fixture.supervisor.shutdown().await.unwrap();
}

#[tokio::test]
async fn cursor_auto_realization_is_not_confirmation_of_an_explicit_agent_request() {
    // Cursor implements Router auto with agent. The provider confirms agent,
    // while the caller only authorized the text auto for this attempt.
    let modes = Modes {
        provider: ProviderKind::Cursor,
        requested: "agent",
        wider: "ask",
    };
    let session = StoredSession::new(SESSION, modes.provider, Some("plan")).await;
    let script = modes
        .expect_change(modes.opening("plan"))
        .respond("mode", json!({"configOptions":modes.options("agent")}));
    let fixture = session.connect(script, modes.behavior()).await;
    let result = change(&fixture, "auto").await.unwrap();
    assert_eq!(result.effective_settings.mode.as_deref(), Some("agent"));
    assert_eq!(saved_mode(&fixture).await.as_deref(), Some("plan"));
    fixture.supervisor.shutdown().await.unwrap();
}
