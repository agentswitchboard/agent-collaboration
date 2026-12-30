use super::*;

#[tokio::test]
async fn managed_antigravity_startup_prunes_stale_router_mcp_cache() {
    use codex_router_state::{
        antigravity_accounts::{
            AntigravityAccountId, AntigravityAccountLabel, AntigravityProfileHome,
            EnrolledPrincipal,
        },
        provider_proxy_database_path,
        sqlite::AsyncSqliteStateStore,
    };

    const ROUTER_ROOT: &str = "ROUTER_AGY_MCP_CACHE_FIXTURE";
    let Some(root) = std::env::var_os(ROUTER_ROOT) else {
        let scratch = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR")).unwrap();
        let home = scratch.path().join("home");
        let home_cache = home.join(".gemini/antigravity-cli/mcp/router-session_01234567");
        fs::create_dir_all(&home_cache).unwrap();
        fs::write(home_cache.join("cache.json"), b"personal").unwrap();
        let router_root = scratch.path().canonicalize().unwrap().join("router");
        fs::create_dir(&router_root).unwrap();
        let module = module_path!().split_once("::").unwrap().1;

        let output = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                &format!("{module}::managed_antigravity_startup_prunes_stale_router_mcp_cache"),
                "--nocapture",
            ])
            .env("HOME", home)
            .env(ROUTER_ROOT, &router_root)
            .kill_on_drop(true)
            .output()
            .await
            .unwrap();

        assert!(
            output.status.success(),
            "fixture test failed: {}\n{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        assert!(router_root.join("pruning-observed").is_file());
        assert_eq!(
            fs::read(home_cache.join("cache.json")).unwrap(),
            b"personal"
        );
        return;
    };
    let root = std::path::PathBuf::from(root);
    node_test_fixture::write_node_fixture(
        &root.join("agy"),
        acp_provider_adapters::ANTIGRAVITY_FIXTURE,
        &serde_json::Value::Null,
    )
    .unwrap();
    let now = "2026-12-12T00:00:00Z".parse().unwrap();
    let id = AntigravityAccountId::new(now).unwrap();
    let profile = root
        .join("antigravity-accounts")
        .join(id.uuid().to_string())
        .join("home");
    write_profile(&profile, "fixture", "1", "0.9");
    let registry = AsyncSqliteStateStore::open(&provider_proxy_database_path(&root))
        .await
        .unwrap();
    registry
        .register_antigravity_account(
            id,
            &AntigravityAccountLabel::parse("fixture").unwrap(),
            &AntigravityProfileHome::parse(&profile).unwrap(),
            &EnrolledPrincipal::from_status("fixture").unwrap(),
            now,
        )
        .await
        .unwrap();
    registry.close().await.unwrap();
    let mcp = profile.join(".gemini/antigravity-cli/mcp");
    let stale = mcp.join("router-session_01234567");
    let user_cache = mcp.join("user-server_01234567");
    fs::create_dir_all(&stale).unwrap();
    fs::create_dir(&user_cache).unwrap();
    fs::write(user_cache.join("cache.json"), b"fixture").unwrap();
    let mut binding = crate::external_provider_supervisor::tests::binding();
    binding.endpoint.endpoint_id = "antigravity-local".to_owned().try_into().unwrap();
    binding.runtime.provider = collaboration_protocol::ProviderKind::Antigravity;

    let rig = SupervisorRig::open(&root, binding).await;
    rig.supervisor.shutdown().await.unwrap();

    assert!(!stale.exists());
    assert_eq!(fs::read(user_cache.join("cache.json")).unwrap(), b"fixture");
    assert_eq!(
        fs::read_to_string(profile.join("starts"))
            .unwrap()
            .lines()
            .count(),
        1
    );
    fs::write(root.join("pruning-observed"), b"complete").unwrap();
}
