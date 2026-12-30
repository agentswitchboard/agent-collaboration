use std::{sync::Arc, time::Duration};

use collaboration_protocol::{
    ConversationBindingIdentity, OperationId, ProviderKind, ProviderOperationKind,
    ProviderRequestedPolicy, ProviderWorkingDirectory, RouterAccess, SessionId,
};
use provider_session_machines::session_lifecycle_machine::RestoreVia;
use router_clock::{ClockInstant, ManualClock, RuntimeClock as _};
use serde_json::json;
use session_event_model::SessionEvent;
use switchboard_session_events::{ProviderSessionEventHub, SETTINGS_SYNC_WAIT};
use switchboard_session_store::ProviderOperationStore;
use switchboard_session_store_contracts::ProviderOperationAdmission;
use tokio::sync::Mutex;

use super::*;
use switchboard_session_store_contracts::ProviderSessionRecord;

struct SettingsFixture {
    store: Arc<Mutex<ProviderOperationStore>>,
    _root: Arc<tempfile::TempDir>,
    clock: Arc<ManualClock>,
    supervisor: ExternalProviderSupervisor,
    hub: Arc<ProviderSessionEventHub>,
    target: SessionRef,
    board_session: message_board::SessionRef,
    record: ProviderSessionRecord,
}

enum Setter<'a> {
    Model,
    Lost,
    Mode {
        reply_at: usize,
        reported: &'a str,
        config_first: bool,
        restore: bool,
    },
}

async fn scripted_settings_fixture(session_id: &str) -> SettingsFixture {
    settings_fixture(session_id, Setter::Model).await
}

async fn settings_fixture(session_id: &str, setter: Setter<'_>) -> SettingsFixture {
    let restoring = matches!(setter, Setter::Mode { restore: true, .. });
    let session = StoredSession::new(
        session_id,
        ProviderKind::ClaudeCode,
        restoring.then_some("default"),
    )
    .await;
    let catalogue = |value: &str| {
        json!({"configOptions": [{
            "id": "model", "name": "Model", "category": "model", "type": "select",
            "currentValue": value,
            "options": [{"value": "old", "name": "Old"}, {"value": "new", "name": "New"}]
        }]})
    };
    let script = crate::provider_test_support::AcpFixtureScript::new()
        .expect_request("init", "initialize", json!({"protocolVersion": 1}))
        .respond(
            "init",
            json!({
                "protocolVersion": 1,
                "agentCapabilities": {"loadSession": true, "mcpCapabilities": {"http": true}},
                "agentInfo": {"name": "settings-sync-fixture", "version": "1"}
            }),
        )
        .expect_request("load", "session/load", json!({"sessionId": session_id}));
    let script = if let Setter::Mode {
        reply_at,
        reported,
        config_first,
        ..
    } = setter
    {
        mode_change(script, session_id, reply_at, reported, config_first)
    } else {
        let script = script
            .respond("load", catalogue("old"))
            .expect_terminal_request(
                "setter",
                "session/set_config_option",
                json!({"sessionId": session_id, "configId": "model", "value": "new"}),
            );
        if matches!(setter, Setter::Lost) {
            script.send(json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":session_id,
                "update":{"sessionUpdate":"current_mode_update","currentModeId":"plan"}}}))
            .expect_terminal_request("until-close","session/close",json!({}))
        } else {
            script.respond("setter", catalogue("new"))
        }
    };

    let fixture = session
        .connect(script, Arc::new(acp_provider_adapters::StandardAcpBehavior))
        .await;
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .unwrap();
    if restoring {
        owner
            .snapshots()
            .wait_for(|s| s.effective_settings().model.as_deref() == Some("haiku"))
            .await
            .unwrap();
    }
    let initial_settings = owner
        .snapshots()
        .borrow()
        .projection
        .settings
        .clone()
        .expect("initial load settings");
    assert_eq!(
        initial_settings.model.as_deref(),
        Some(if restoring {
            "haiku"
        } else if matches!(setter, Setter::Mode { .. }) {
            "sonnet"
        } else {
            "old"
        })
    );
    assert!(
        fixture
            .hub
            .wait_for_applied_settings(&fixture.board_session, &initial_settings)
            .await,
        "initial load settings must reach owner_hub"
    );

    fixture
}

#[path = "settings/provider_fast_evidence_test.rs"]
mod fast_evidence;
#[path = "settings/provider_mode_persistence_test.rs"]
mod mode_persistence;

struct StoredSession {
    root: Arc<tempfile::TempDir>,
    identity: collaboration_protocol::ProviderBindingIdentity,
    target: SessionRef,
}

impl StoredSession {
    fn empty(session_id: &str, provider: ProviderKind) -> Self {
        let root = tempfile::tempdir().expect("temporary root");

        let mut identity = crate::external_provider_supervisor::tests::binding();
        identity.runtime.provider = provider;
        identity.endpoint.endpoint_id = collaboration_protocol::EndpointId::try_from(
            provider.canonical_endpoint_id().to_owned(),
        )
        .expect("endpoint id");
        let target = SessionRef {
            endpoint: identity.endpoint.clone(),
            session_id: SessionId::try_from(session_id.to_owned()).expect("session id"),
        };
        Self {
            root: Arc::new(root),
            identity,
            target,
        }
    }

    async fn new(session_id: &str, provider: ProviderKind, prior: Option<&str>) -> Self {
        let session = Self::empty(session_id, provider);
        let root = &session.root;
        let target = session.target.clone();
        let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .expect("operation store");
        let mut record = ProviderSessionRecord {
            desired_state: Default::default(),
            target: target.clone(),
            working_directory: ProviderWorkingDirectory::try_from(
                root.path().display().to_string(),
            )
            .expect("working directory"),
            requested_policy: ProviderRequestedPolicy {
                access: RouterAccess::WriteRestricted,
            },
            created_by: target.clone().into(),
            approver: target.clone().into(),
            updated_at_ms: 0,
            resume: Default::default(),
            antigravity_account_id: (provider == ProviderKind::Antigravity)
                .then(uuid::Uuid::now_v7),
        };

        record.resume.requested_mode = prior.map(str::to_owned);
        store.record_session(&record).await.expect("record session");
        session
    }

    async fn connect(
        &self,
        script: crate::provider_test_support::AcpFixtureScript,
        behavior: Arc<dyn acp_client_runtime::ProviderBehavior>,
    ) -> SettingsFixture {
        let root = self.root.clone();
        let identity = self.identity.clone();
        let target = self.target.clone();
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let mut store = ProviderOperationStore::open(&root.path().join("operations.sqlite"))
            .await
            .unwrap();
        let record = store.session_record(&target).await.unwrap().unwrap();
        let operation = OperationId::generate();

        store
            .admit(ProviderOperationAdmission {
                operation_id: operation.clone(),
                operation_kind: ProviderOperationKind::ConversationLoad,
                binding: ConversationBindingIdentity::ExternalProvider {
                    binding: identity.clone(),
                },
                admitted_at_ms: 0,
            })
            .await
            .expect("admit load");
        store
            .record_target(&operation, &target, 0)
            .await
            .expect("record target");
        store
            .mark_may_have_dispatched(&operation, 0)
            .await
            .expect("mark dispatched");

        let store = Arc::new(Mutex::new(store));
        let (supervisor, hub) = crate::provider_test_support::bind_scripted_provider(
            identity,
            script.launch(),
            store.clone(),
            behavior,
            clock.clone(),
        )
        .await
        .expect("bind scripted provider");
        let owner = supervisor
            .session_owner_for(&target)
            .expect("session owner");
        owner
            .restore_explicit(
                operation.as_str().parse().expect("operation uuid"),
                RestoreVia::Load,
                Box::new(record.clone()),
            )
            .await
            .expect("restore live session");

        let board_session = ProviderIdentity::session_to_board(&target).expect("board session");
        SettingsFixture {
            store,
            _root: root,
            record,
            clock,
            supervisor,
            hub,
            target,
            board_session,
        }
    }
}

async fn latest_hub_model(
    hub: &ProviderSessionEventHub,
    board_session: message_board::SessionRef,
) -> Option<String> {
    let attachment = hub
        .attach_loaded_live(&board_session)
        .await
        .expect("independent hub attachment");
    attachment
        .snapshot
        .iter()
        .rev()
        .find_map(|event| match &event.event {
            SessionEvent::SettingsChanged { settings } => settings.model.clone(),
            _ => None,
        })
}

#[test]
fn unknown_setting_outcome_preserves_the_complete_public_failure() {
    let target = crate::external_provider_supervisor::tests::requester();
    let failure = setting_outcome_unknown(&target, ProviderSettingKind::Mode, "ask".to_owned());

    assert_eq!(failure.kind, ProviderSettingsFailureKind::OutcomeUnknown);
    assert!(failure.stage.is_none());
    assert_eq!(failure.target, Some(target));
    assert_eq!(failure.setting, Some(ProviderSettingName::Mode));
    assert_eq!(failure.value.as_deref(), Some("ask"));
    assert!(failure.advertised.is_empty());
    assert_eq!(
        failure.message,
        "provider setting outcome is unknown; Session remains gated"
    );
}

#[tokio::test]
async fn set_waits_for_owner_hub_settings_before_returning_when_history_is_held() {
    let fixture = scripted_settings_fixture("settings-sync-session").await;
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .expect("session owner");

    // Hold the session history lock so the hub inbox cannot apply the upcoming SettingsChanged
    // batch until we release it (forcing the exact race where a queued save holds publication).
    let held = fixture
        .hub
        .hold_history_for_test(fixture.board_session.clone())
        .await;
    let mut snapshots = owner.snapshots();
    let set_future = set(
        &fixture.supervisor,
        ProviderSettingsSetRequest {
            target: fixture.target.clone(),
            actor: fixture.target.clone().into(),
            setting: ProviderSettingName::Model,
            value: "new".to_owned(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::OwnerSocket,
    );
    tokio::pin!(set_future);

    // 1. Owner settles the provider setting to "new", but `set` MUST stay pending while the hub
    //    cannot apply SettingsChanged yet.
    tokio::select! {
        result = &mut set_future => {
            panic!("provider_settings_control::set returned before hub applied SettingsChanged: {result:?}");
        }
        settled = snapshots.wait_for(|snapshot| {
            !snapshot.setting_in_progress
                && snapshot
                    .projection
                    .settings
                    .as_ref()
                    .and_then(|settings| settings.model.as_deref())
                    == Some("new")
        }) => {
            settled.expect("owner settled model=new");
        }
    }
    tokio::select! {
        result = &mut set_future => {
            panic!("provider_settings_control::set bypassed owner_hub wait while history was held: {result:?}");
        }
        () = fixture.clock.not_due_check_now(ClockInstant::ZERO.after(SETTINGS_SYNC_WAIT)) => {}
    }

    // 2. Release the history lock so the hub applies SettingsChanged; `set` now returns and an
    //    immediate independent hub readback already shows model = "new".
    drop(held);
    let applied = set_future.await.expect("setting change succeeds");
    assert_eq!(applied.effective_settings.model.as_deref(), Some("new"));
    assert_eq!(
        latest_hub_model(&fixture.hub, fixture.board_session.clone())
            .await
            .as_deref(),
        Some("new"),
        "independent hub readback must already observe model=new the moment set() returns"
    );

    fixture
        .supervisor
        .shutdown()
        .await
        .expect("supervisor shutdown");
}

/// B6: when hub history stays held past `SETTINGS_SYNC_WAIT`, `set()` MUST return
/// `Unavailable` noting that the provider applied the setting rather than silent `Ok`; once
/// history is released, an independent hub readback reflects the applied setting.
#[tokio::test]
async fn set_returns_unavailable_when_owner_hub_wait_expires_and_later_readback_sees_setting() {
    let fixture = scripted_settings_fixture("settings-timeout-session").await;
    let owner = fixture
        .supervisor
        .session_owner_for(&fixture.target)
        .expect("session owner");

    let held = fixture
        .hub
        .hold_history_for_test(fixture.board_session.clone())
        .await;
    let mut snapshots = owner.snapshots();
    let set_future = set(
        &fixture.supervisor,
        ProviderSettingsSetRequest {
            target: fixture.target.clone(),
            actor: fixture.target.clone().into(),
            setting: ProviderSettingName::Model,
            value: "new".to_owned(),
            full_access_approval_id: None,
        },
        SettingsTransportAuthority::OwnerSocket,
    );
    tokio::pin!(set_future);

    tokio::select! {
        result = &mut set_future => {
            panic!("set returned before owner settled model=new: {result:?}");
        }
        settled = snapshots.wait_for(|snapshot| {
            !snapshot.setting_in_progress
                && snapshot
                    .projection
                    .settings
                    .as_ref()
                    .and_then(|settings| settings.model.as_deref())
                    == Some("new")
        }) => {
            settled.expect("owner settled model=new");
        }
    }

    // Step the injected clock while polling `set_future` so `wait_for_applied_settings` is
    // guaranteed to arm its deadline before the clock crosses `SETTINGS_SYNC_WAIT`.
    let started_wait = fixture.clock.monotonic_now();
    let err = loop {
        tokio::select! {
            biased;
            result = &mut set_future => {
                break result.expect_err("expired hub sync wait must not return silent Ok");
            }
            () = tokio::task::yield_now() => {
                fixture
                    .clock
                    .advance(Duration::from_secs(1))
                    .expect("advance injected clock");
            }
        }
    };
    assert!(
        fixture
            .clock
            .monotonic_now()
            .saturating_duration_since(started_wait)
            >= SETTINGS_SYNC_WAIT,
        "wait must not expire before SETTINGS_SYNC_WAIT"
    );
    assert_eq!(err.kind, ProviderSettingsFailureKind::Unavailable);
    assert!(
        err.message.contains("provider applied the setting"),
        "error must preserve that the provider applied the setting: {}",
        err.message
    );
    assert_eq!(err.setting, Some(ProviderSettingName::Model));
    assert_eq!(err.value.as_deref(), Some("new"));

    // Release history: once queued publication applies, independent hub readback observes "new".
    drop(held);
    let expected = owner
        .snapshots()
        .borrow()
        .projection
        .settings
        .clone()
        .expect("settled settings");
    assert!(
        fixture
            .hub
            .wait_for_applied_settings(&fixture.board_session, &expected)
            .await,
        "hub projection catches up once history lock releases"
    );
    assert_eq!(
        latest_hub_model(&fixture.hub, fixture.board_session.clone())
            .await
            .as_deref(),
        Some("new")
    );

    fixture
        .supervisor
        .shutdown()
        .await
        .expect("supervisor shutdown");
}

#[path = "settings/provider_settings_order_test.rs"]
mod provider_settings_order_test;
use provider_settings_order_test::mode_change;
