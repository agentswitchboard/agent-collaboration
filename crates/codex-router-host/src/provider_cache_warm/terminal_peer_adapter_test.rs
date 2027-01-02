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

#[tokio::test]
async fn terminal_compaction_reads_only_the_latest_substantive_record_in_the_tail() {
    use std::io::Write;
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join(".claude");
    let project = home.join("projects/proj");
    std::fs::create_dir_all(&project).unwrap();
    let peers = ClaudePeers::new(Arc::new(ClaudeCodeSessionRegistry::new(
        home.join("sessions"),
    )));
    assert!(!peers.last_activity_was_idle_compaction("missing").await);
    let boundary = r#"{"type":"system","subtype":"compact_boundary"}"#;
    let tag = r#"{"type":"system","tag":"compacted_while_away"}"#;
    let path = project.join("session.jsonl");
    for marker in [boundary, tag] {
        let mut file = std::fs::File::create(&path).unwrap();
        writeln!(file, "{}\n{marker}", "x".repeat(33000)).unwrap();
        for kind in ["last-prompt", "ai-title", "mode", "api-request-route"] {
            writeln!(file, "{}", json!({"type":kind})).unwrap();
        }
        assert!(peers.last_activity_was_idle_compaction("session").await);
        writeln!(file, r#"{{"type":"assistant"}}"#).unwrap();
        assert!(!peers.last_activity_was_idle_compaction("session").await);
    }
    std::fs::write(&path, format!("{boundary}\n{}", "x".repeat(32768))).unwrap();
    assert!(!peers.last_activity_was_idle_compaction("session").await);
    std::fs::write(home.join("projects/escape.jsonl"), tag).unwrap();
    for invalid in ["../escape", "a/b", "a\\b", "..", ""] {
        assert!(!peers.last_activity_was_idle_compaction(invalid).await);
    }
}

#[cfg(unix)]
#[tokio::test]
async fn terminal_compaction_refuses_a_symlinked_transcript() {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().join("projects/proj");
    std::fs::create_dir_all(&project).unwrap();
    let peers = ClaudePeers::new(Arc::new(ClaudeCodeSessionRegistry::new(
        root.path().join("sessions"),
    )));
    let transcript = project.join("original.jsonl");
    std::fs::write(
        &transcript,
        r#"{"type":"system","subtype":"compact_boundary"}"#,
    )
    .unwrap();
    std::os::unix::fs::symlink(&transcript, project.join("linked.jsonl")).unwrap();

    assert!(peers.last_activity_was_idle_compaction("original").await);
    assert!(!peers.last_activity_was_idle_compaction("linked").await);
}
