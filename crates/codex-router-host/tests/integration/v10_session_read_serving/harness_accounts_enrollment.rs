#![deny(clippy::wildcard_enum_match_arm)]
use super::stack::{
    FixtureSessionKey, central_with_ticket_key, enroll_mac, loopback_link, message_system_fixture,
    private_directory,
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
