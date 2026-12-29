use super::{
    Arc, ClaudeCodeSessionRegistry, ClaudePeers, TerminalClaudePeerPort, TerminalWarmWriteOutcome,
};
use codex_router_test_support::owned_peer_fixture::PeerFixture;
use collaboration_runtime::provider_cache_warm::WARM_PROMPT_TEXT;
use serde_json::json;
use std::os::unix::fs::PermissionsExt as _;

#[tokio::test]
async fn only_the_observed_idle_cli_receives_the_warm_message() {
    let root = tempfile::tempdir_in("/tmp").unwrap();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let endpoint = serde_json::from_value(
        json!({"serviceId":"019f0000-0000-7000-8000-000000000003","endpointId":"claude-local"}),
    )
    .unwrap();
    let fixture = PeerFixture::start_in_registry_with_session(
        root.path(),
        &endpoint,
        "019f0000-0000-7000-8000-000000000001"
            .to_owned()
            .try_into()
            .unwrap(),
    )
    .await
    .unwrap();
    let path = root.path().join(format!("{}.json", std::process::id()));
    let mut record: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    *record.get_mut("status").unwrap() = json!("idle");
    let started = record.get("startedAt").unwrap().clone();
    record
        .as_object_mut()
        .unwrap()
        .insert("statusUpdatedAt".to_owned(), started.clone());
    std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    let registry = Arc::new(ClaudeCodeSessionRegistry::new(root.path().to_owned()));

    let peers = ClaudePeers::new(registry);
    let inventory = peers.live_interactive_cli_sessions().await.unwrap();
    let [peer] = inventory.as_slice() else {
        panic!("one CLI expected")
    };
    let send = || peers.write_warm_if_idle(peer.session_id.clone(), WARM_PROMPT_TEXT.to_owned());
    record["statusUpdatedAt"] = json!(started.as_i64().unwrap() + 1_000);
    std::fs::write(&path, serde_json::to_vec(&record).unwrap()).unwrap();
    assert_eq!(send().await, TerminalWarmWriteOutcome::Unavailable);
    assert_eq!(fixture.count_after_barrier().await.unwrap(), 0);

    assert_eq!(
        peers.live_interactive_cli_sessions().await.unwrap().len(),
        1
    );
    assert_eq!(send().await, TerminalWarmWriteOutcome::Delivered);
    assert_eq!(
        fixture
            .count_matching_after_barrier(WARM_PROMPT_TEXT)
            .await
            .unwrap(),
        1
    );
    fixture.shutdown().await.unwrap();
    assert!(
        peers
            .live_interactive_cli_sessions()
            .await
            .unwrap()
            .is_empty()
    );
}
