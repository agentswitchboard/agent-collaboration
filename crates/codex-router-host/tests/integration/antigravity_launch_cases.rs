use super::{AsyncReadExt, Rig, UnixListener, fs};
use codex_router_host::{
    CollaborationRuntime, CollaborationRuntimeInputs, ExternalProviderLaunchBinding,
    ExternalProviderStartup,
};
use collaboration_client::CollaborationClient;
use collaboration_protocol::EndpointAvailability;
use std::os::unix::fs::PermissionsExt;

#[tokio::test]
async fn zero_profiles_publish_guidance_without_launching_the_default_agent() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    let marker = path.join("launch-attempts");
    node_test_fixture::write_node_fixture(
        &path.join("agy"),
        acp_provider_adapters::ANTIGRAVITY_FIXTURE,
        &serde_json::json!({"launchReceipt":marker}),
    )
    .unwrap();
    let mut binding =
        ExternalProviderLaunchBinding::antigravity(path.join("agy"), vec!["acp".into()]).unwrap();
    binding.antigravity_root = Some(path.to_owned());
    let host = CollaborationRuntime::start_isolated_fixture_without_central_auth(
        CollaborationRuntimeInputs {
            directory: path.into(),
            codex_home: path.into(),
            backend_socket: path.join("unused.sock"),
            mcp_bind: ([127, 0, 0, 1], 0).into(),
            native_schema: None,
            peer_registry_directory: None,
            remote_control_server_name: None,
            owner_human_id: None,
        },
        vec![ExternalProviderStartup::Launch(binding)],
    )
    .await
    .unwrap();
    let client = CollaborationClient::connect(path, "no-profile-test", "1")
        .await
        .unwrap();
    let endpoints = client.list_endpoints().await.unwrap().endpoints;
    let mut matches = endpoints
        .into_iter()
        .filter(|e| String::from(e.endpoint.endpoint_id.clone()) == "antigravity-local");
    let endpoint = matches.next().unwrap();
    assert!(matches.next().is_none());
    assert!(endpoint.channels.is_empty());
    let EndpointAvailability::Unavailable { fix: Some(fix), .. } = endpoint.availability else {
        panic!("zero profiles must advertise the enrollment step")
    };
    assert!(String::from(fix).contains("codex-router account antigravity add --label"));
    host.shutdown().await.unwrap();
    assert!(!marker.exists(), "unprofiled AGY executable was invoked");
}

#[tokio::test]
async fn shutdown_reaps_the_profile_process_group_including_its_descendant() {
    let rig = Rig::new().await;
    let listener = UnixListener::bind(rig.profile(0).join("descendant.sock")).unwrap();
    let runtime = rig.start().await;
    let (mut witness, _) = listener.accept().await.unwrap();
    let child = witness.read_u32().await.unwrap();
    let parent = fs::read_to_string(rig.profile(0).join("starts"))
        .unwrap()
        .trim()
        .parse::<i32>()
        .unwrap();
    assert_ne!(child.cast_signed(), parent);
    let pid = rustix::process::Pid::from_raw(child.cast_signed()).unwrap();
    assert_eq!(
        rustix::process::getpgid(Some(pid))
            .unwrap()
            .as_raw_nonzero()
            .get(),
        parent
    );
    let mut byte = [0u8; 1];
    assert_eq!(
        witness.try_read(&mut byte).unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    runtime.host.shutdown().await.unwrap();
    assert_eq!(
        witness.read(&mut byte).await.unwrap(),
        0,
        "the descendant socket must close on group teardown"
    );
}
