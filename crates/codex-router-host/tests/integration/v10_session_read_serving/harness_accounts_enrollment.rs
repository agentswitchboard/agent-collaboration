#![deny(clippy::wildcard_enum_match_arm)]
use super::publisher_clock::{PUBLISHER_BUDGET, advance_a_waiting_publisher, until};
use super::stack::{
    FixtureSessionKey, V10MacHandles, central_with_ticket_key, enroll_mac, loopback_link,
    message_system_fixture, observed_message_system_fixture_with_mode, private_directory,
};
use codex_router_host::{CollaborationRuntime, CollaborationRuntimeInputs, MessageSystemTestStart};
use codex_router_secret_store::data_key_custody::KeychainDataKeyCustody;
use router_clock::ManualClock;
use std::sync::Arc;
use switchboard_message_system::test_support::EPOCH;
use switchboard_ticket_authority::LocalOwnerProofAuthority;

#[tokio::test]
async fn authenticated_account_startup_requires_the_stored_machine_identity() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let central = central_with_ticket_key(clock.clone()).await;
    let temp = tempfile::tempdir().expect("private root");
    let (enrolled, machine) = enroll_mac(&central, temp.path(), clock.clone(), None).await;
    let enrolled = Arc::new(enrolled);
    let empty = private_directory(&temp.path().join("empty"));
    for (root, should_start) in [(empty.as_path(), false), (enrolled.root(), true)] {
        let service = tempfile::tempdir().expect("service");
        let directory = private_directory(&service.path().join("c"));
        let proofs =
            LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw()).expect("proofs");
        let start = MessageSystemTestStart {
            router_root: root.to_owned(),
            message_system: message_system_fixture(
                enrolled.clone(),
                loopback_link(&central),
                clock.clone(),
            ),
            local_owner_proofs: proofs.verifier(),
            tailscale: None,
            session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                root.join("secrets"),
                Arc::new(FixtureSessionKey),
            )),
        };
        let result = CollaborationRuntime::start_authenticated_account_fixture(
            CollaborationRuntimeInputs {
                directory,
                codex_home: root.join("codex"),
                backend_socket: service.path().join("b.sock"),
                mcp_bind: ([127, 0, 0, 1], 0).into(),
                native_schema: None,
                peer_registry_directory: Some(root.join("peers")),
                remote_control_server_name: None,
                owner_human_id: None,
                mcp_stdio_bridge: None,
            },
            start,
            clock.clone(),
        )
        .await;
        if !should_start {
            let error = result.err().expect("unregistered Host must refuse");
            assert_eq!(
                error.to_string(),
                "account routing requires an enrolled machine"
            );
            assert!(!root.join("harness-accounts.sqlite").exists());
            continue;
        }
        let runtime = result.expect("enrolled Host");
        assert_ne!(String::from(runtime.service_id().clone()), machine.as_str());
        assert_eq!(
            runtime
                .harness_accounts()
                .expect("accounts")
                .enrolled_machine_for_test(),
            &machine
        );
        assert!(root.join("harness-accounts.sqlite").is_file());
        runtime.shutdown().await.expect("shutdown");
    }
}

use central_link_protocol::{
    CentralLinkRpc, DataFrame, FrameDirection, LinkFrame, TypedCallResult, encode_text,
    person_link_rpc::{MachineOnboardingReply, MachineOnboardingRpc, OnboardingCeremonyStateWire},
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::signin_fixtures::OWNER;
use collaboration_central_tokio::test_support::MachineLinkFixture;
use router_clock::RuntimeClock;
use serde_json::json;
use std::{collections::BTreeMap, time::Duration};

async fn read_snapshots(
    central: &MachineLinkFixture,
    machine: &workspace_ids::MachineId,
) -> BTreeMap<String, i64> {
    let organization = central
        .host
        .central(&central.organization_id)
        .await
        .expect("fixture organization");
    let rows=organization.runtime().statement_host().read(Statement{
        sql:"SELECT s.harness,s.snapshot_revision FROM machine_harness_snapshots s
        JOIN machine_handoff_keys k ON k.enrollment_id=s.enrollment_id AND k.machine_id=s.machine_id AND k.organization_id=s.organization_id
        WHERE s.machine_id=? AND s.owner_person_id=? ORDER BY s.harness",
        args:vec![SqlValue::Text(machine.as_str().to_owned()),SqlValue::Text(OWNER.into())]
    }).await.expect("published snapshot rows");
    rows.rows
        .into_iter()
        .map(|row| {
            let [SqlValue::Text(kind), SqlValue::Integer(revision)] = row.as_slice() else {
                panic!("expected harness and revision")
            };
            (kind.clone(), revision.get())
        })
        .collect()
}

type LinkObserver = Arc<std::sync::Mutex<Option<V10MacHandles>>>;

fn drive_link_retry(clock: &ManualClock, observer: &LinkObserver) {
    use switchboard_message_system::test_support::DriverWait;
    let wait = observer
        .lock()
        .expect("link observer")
        .as_ref()
        .map(|mac| *mac.driver_waits.borrow());
    let until = match wait {
        Some(DriverWait::SocketlessRetry { until } | DriverWait::RegistrationRetry { until }) => {
            until
        }
        None | Some(DriverWait::Busy | DriverWait::Idle) => return,
    };
    let now = clock.monotonic_now();
    if until > now {
        clock
            .advance(until.saturating_duration_since(now))
            .expect("link retry");
    }
}

async fn published(
    central: &MachineLinkFixture,
    machine: &workspace_ids::MachineId,
    change: Option<(&BTreeMap<String, i64>, &str, &LinkObserver)>,
) -> BTreeMap<String, i64> {
    let end = central.clock.monotonic_now() + PUBLISHER_BUDGET;
    loop {
        let rows = read_snapshots(central, machine).await;
        let published = change.is_none_or(|(old, kind, _)| rows.get(kind) > old.get(kind));
        if rows.len() == 5 && published {
            if let Some((old, changed, _)) = change {
                for (name, revision) in old {
                    if name != changed {
                        assert_eq!(rows.get(name), Some(revision), "unchanged harness {name}");
                    }
                }
            }
            assert_eq!(
                rows.keys().map(String::as_str).collect::<Vec<_>>(),
                ["antigravity", "claude", "codex", "cursor", "grok"]
            );
            return rows;
        }
        assert!(
            central.clock.monotonic_now() < end,
            "expected initial snapshots or changed harness never reached Central: {rows:?}, waiting for {:?}",
            change.map(|(_, name, _)| name)
        );
        // Registration publishes immediately. Only a reconnect or change can
        // need a retry timer. Other startup tasks also schedule short timers.
        if let Some((_, _, observer)) = change {
            drive_link_retry(&central.clock, observer);
        }
        tokio::task::yield_now().await;
    }
}

pub(super) async fn owner_call(
    central: &MachineLinkFixture,
    body: serde_json::Value,
) -> MachineOnboardingReply {
    let request = MachineOnboardingRpc::request(
        serde_json::from_value(json!({"target":central.organization_id,"body":body}))
            .expect("valid owner operation"),
    );
    MachineOnboardingRpc::take_reply(owner_rpc(central, request).await)
        .expect("onboarding answer")
        .body
}

/// The key this Mac published for sealed answers.
pub(super) async fn machine_handoff_key(
    central: &MachineLinkFixture,
    machine: &workspace_ids::MachineId,
) -> String {
    let organization = central.host.central(&central.organization_id).await;
    let rows = organization
        .expect("organization")
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT ml_dsa_65_public_key_b64 FROM machine_handoff_keys WHERE machine_id=?",
            args: vec![SqlValue::Text(machine.as_str().into())],
        })
        .await
        .expect("read key");
    let Some(SqlValue::Text(key)) = rows.rows.first().and_then(|row| row.first()) else {
        panic!("missing key")
    };
    key.clone()
}

async fn owner_rpc(
    central: &MachineLinkFixture,
    request: central_link_protocol::CentralCall,
) -> central_link_protocol::CentralCallReply {
    let now = central.clock.utc_now().timestamp_millis();
    let person=serde_json::from_value(json!({
        "connectionId":"019f0000-0000-7000-8000-00000000da41","clientType":"web","personId":OWNER,
        "sessionId":"019f0000-0000-7000-8000-00000000da42","organizationId":central.organization_id,
        "permissions":[],"authorizationSnapshotAtMs":now,"authorizationSnapshotValidUntilMs":now+300000,
        "personRevision":4,"organizationRevision":3,"sessionExpiresAtMs":now+500000,
        "secondFactor":{"at":now/1000,"method":"passkey"}
    })).expect("authenticated owner fixture");
    let frame = LinkFrame::Data(DataFrame::CallCentral {
        correlation_id: "019f0000-0000-7000-8000-00000000da43"
            .parse()
            .expect("call ID"),
        request: Box::new(request),
    });
    let text = encode_text(&frame, FrameDirection::ToCentral).expect("encode onboarding");
    let organization = central
        .host
        .central(&central.organization_id)
        .await
        .expect("fixture organization");
    let TypedCallResult::Answered { reply } = organization
        .fixture_harness_person(&person, &text)
        .await
        .expect("dispatch owner call")
    else {
        panic!("owner call refused by link")
    };
    reply
}

#[tokio::test]
async fn mac_speaks_first_and_sends_only_the_changed_harness_on_reconnect() {
    let _diagnostics = tracing::subscriber::set_default(
        tracing_subscriber::fmt()
            .with_ansi(false)
            .with_max_level(tracing::Level::WARN)
            .with_writer(std::io::stderr)
            .finish(),
    );
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("epoch")));
    let mut central = central_with_ticket_key(clock.clone()).await;
    let temp = tempfile::tempdir().expect("fixture root");
    let (enrolled, machine) = enroll_mac(
        &central,
        temp.path(),
        clock.clone(),
        Some(OWNER.parse().expect("owner")),
    )
    .await;
    let root = enrolled.root().to_owned();
    let service = tempfile::tempdir().expect("service root");
    let proofs =
        LocalOwnerProofAuthority::new(rustix::process::geteuid().as_raw()).expect("proofs");
    let observer = LinkObserver::default();
    let runtime = CollaborationRuntime::start_authenticated_account_fixture(
        CollaborationRuntimeInputs {
            directory: private_directory(&service.path().join("c")),
            codex_home: root.join("codex"),
            backend_socket: service.path().join("b.sock"),
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            native_schema: None,
            peer_registry_directory: Some(root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: None,
            mcp_stdio_bridge: None,
        },
        MessageSystemTestStart {
            router_root: root.clone(),
            message_system: observed_message_system_fixture_with_mode(
                Arc::new(enrolled),
                loopback_link(&central),
                clock.clone(),
                tokio::sync::watch::channel(false).0,
                false,
                Some(observer.clone()),
            ),
            local_owner_proofs: proofs.verifier(),
            tailscale: None,
            session_key_custody: Some(KeychainDataKeyCustody::with_keychain(
                root.join("secrets"),
                Arc::new(FixtureSessionKey),
            )),
        },
        clock.clone(),
    )
    .await
    .expect("start authenticated account Host");
    let first = published(&central, &machine, None).await;
    // A missing target proves that Begin reached profile resolution without launching a real CLI.
    let begun = owner_call(
        &central,
        json!({"operation":"begin","operationId":"019f0000-0000-7000-8000-00000000da44",
        "machineId":machine,"harness":"claude","method":"browserCodePaste","profileLabel":"Browser",
        "targetProfileId":"019f0000-0000-7000-8000-00000000da45","expiresInSeconds":60}),
    )
    .await;
    let MachineOnboardingReply::Status { ceremony_id, .. } = begun else {
        panic!("browser Begin never reached the Mac")
    };
    loop {
        if let MachineOnboardingReply::Status {
            state: OnboardingCeremonyStateWire::Failed,
            last_error_code,
            ..
        } = owner_call(
            &central,
            json!({"operation":"readStatus","ceremonyId":ceremony_id}),
        )
        .await
        {
            assert_eq!(last_error_code.as_deref(), Some("profile_not_found"));
            break;
        }
        tokio::task::yield_now().await;
    }
    central.interrupt_link().await.expect("drop link");
    use switchboard_account_contracts::{
        AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
        CreditUsagePolicy, HarnessAuthMethod, ProfileAdminStatus,
    };
    // A disabled local addition changes only the Codex snapshot and cannot start a provider.
    let store = runtime
        .harness_accounts()
        .expect("accounts")
        .controller()
        .store();
    store
        .save_profile(&AccountProfile {
            profile_id: AccountProfileId::new_v7(1, [7; 10]),
            label: "offline".to_owned().try_into().expect("label"),
            harness: AccountHarnessKind::Codex,
            owner_person_id: OWNER.parse().expect("owner"),
            auth_method: HarnessAuthMethod::OAuth,
            local_principal_digest: None,
            principal_slot_id: None,
            admin_status: ProfileAdminStatus::Disabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .expect("offline profile");
    assert_eq!(read_snapshots(&central, &machine).await, first);
    central.resume_link().await.expect("reopen listener");
    published(&central, &machine, Some((&first, "codex", &observer))).await;
    runtime.shutdown().await.expect("stop Host");
    central.close().await.expect("stop Central");
}

#[path = "harness_accounts_sign_in.rs"]
mod sign_in;
