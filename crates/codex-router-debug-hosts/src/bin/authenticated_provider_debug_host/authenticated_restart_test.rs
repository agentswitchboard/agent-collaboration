use super::*;
use crate::{launch_options::ProviderCommand, launch_provider, start_runtime};
use central_storage::SqlValue;
use clap::Parser as _;
use collaboration_protocol::ServiceManifest;
use collaboration_protocol::{
    ChannelDescription, EndpointAvailability, EndpointInventory, ProviderTransport,
};
use serde_json::Value;

#[test]
fn codex_readiness_uses_the_native_utc_timestamp_format() {
    let clock = router_clock::ManualClock::new("2030-03-17T17:48:55.123456Z".parse().unwrap());
    let observed = crate::backend_observation_time(&clock).unwrap();
    assert_eq!(String::from(observed), "2030-03-17T17:48:55.123Z");
}

#[tokio::test]
async fn resume_clears_a_dangling_codex_rendezvous() {
    let clock = router_clock::ManualClock::new(Default::default());
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let link = directory.path().join("rendezvous");
    std::os::unix::fs::symlink(directory.path().join("gone.sock"), &link).unwrap();

    crate::clear_stale_codex_socket(&link, &clock)
        .await
        .unwrap();

    assert_eq!(
        link.symlink_metadata().unwrap_err().kind(),
        std::io::ErrorKind::NotFound
    );
}

#[tokio::test]
async fn resume_removes_only_the_stale_codex_rendezvous() {
    use std::os::unix::{fs::symlink, net::UnixListener};
    let clock = router_clock::ManualClock::new(Default::default());
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let socket = directory.path().join("socket");
    let link = directory.path().join("rendezvous");
    let listener = UnixListener::bind(&socket).unwrap();
    symlink(&socket, &link).unwrap();
    assert!(
        crate::clear_stale_codex_socket(&link, &clock)
            .await
            .is_err()
    );
    assert!(link.is_symlink());
    drop(listener);
    crate::clear_stale_codex_socket(&link, &clock)
        .await
        .unwrap();
    assert!(!link.is_symlink());
    assert!(socket.try_exists().unwrap());
    crate::clear_stale_codex_socket(&socket, &clock)
        .await
        .unwrap();
    assert!(!socket.try_exists().unwrap());
    std::fs::write(&link, b"keep").unwrap();
    assert!(
        crate::clear_stale_codex_socket(&link, &clock)
            .await
            .is_err()
    );
    assert_eq!(std::fs::read(&link).unwrap(), b"keep");
}

#[test]
fn isolated_codex_home_stays_private_and_retains_local_state_on_resume() {
    use std::os::unix::fs::PermissionsExt as _;
    let directory = tempfile::tempdir_in("/tmp").unwrap();
    let home = directory.path().canonicalize().unwrap();
    std::fs::create_dir(home.join(".codex")).unwrap();
    std::fs::write(home.join(".codex/auth.json"), b"outside fixture").unwrap();
    let mut options = crate::Arguments::try_parse_from([
        "host",
        "--run-directory",
        home.to_str().unwrap(),
        "--codex-executable",
        std::env::current_exe().unwrap().to_str().unwrap(),
    ])
    .unwrap()
    .validate(&home, None)
    .unwrap();
    options.run.push("run");
    host_context::prepare_directory(&options).unwrap();
    let isolated = options.run.join("codex-home");
    assert_eq!(
        isolated.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    let local = isolated.join("auth.json");
    assert!(!local.try_exists().unwrap());
    std::fs::write(&local, b"fixture").unwrap();
    options.mode = LaunchMode::Resume;
    host_context::prepare_directory(&options).unwrap();
    assert_eq!(std::fs::read(local).unwrap(), b"fixture");
    assert_eq!(
        isolated.metadata().unwrap().permissions().mode() & 0o777,
        0o700
    );
    std::fs::set_permissions(&isolated, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(host_context::prepare_directory(&options).is_err());
}

async fn check_provider_startup(
    options: &LaunchOptions,
    clock: Arc<dyn RuntimeClock>,
) -> HostResult<()> {
    host_context::prepare_directory(options)?;
    let previous = match options.mode {
        LaunchMode::Fresh => None,
        LaunchMode::Resume => Some(host_context::read_enrollment(options)?),
    };
    let central = LocalCentral::start(&options.run, clock.clone()).await?;
    let (mut providers, proxy) = launch_provider(options).await?;
    if proxy.is_some() {
        return Err("direct Claude launch started a proxy".into());
    }
    for provider in &mut providers {
        if let crate::ExternalProviderStartup::Launch(binding) = provider
            && binding.provider == collaboration_protocol::ProviderKind::ClaudeCode
        {
            // Resolve the fixture's global CLI without relying on an installed Claude.
            let command = options.claude.as_ref().ok_or("missing fixture command")?;
            if options.mode == LaunchMode::Fresh {
                std::os::unix::fs::symlink(&command.executable, options.run.join("claude"))?;
            }
            binding
                .launch
                .environment
                .push(("PATH".into(), options.run.display().to_string()));
        }
    }
    let (runtime, context) = Box::pin(start_runtime(
        options, &central, clock, providers, None, previous,
    ))
    .await?;
    let observed: HostResult<EndpointInventory> = async {
        context.publish()?;
        let manifest = serde_json::from_reader(std::fs::File::open(
            options.run.join("agent-communication/service.json"),
        )?)?;
        let reply = call(&manifest, None, false, "endpoints_list", json!({})).await?;
        Ok(serde_json::from_value(reply)?)
    }
    .await;
    runtime.shutdown().await?;
    central.close().await?;
    let inventory = observed?;
    for id in ["antigravity-local", "claude-local"] {
        let description = inventory
            .endpoints
            .iter()
            .find(|entry| String::from(entry.endpoint.endpoint_id.clone()) == id)
            .ok_or_else(|| format!("missing endpoint {id}"))?;
        if !matches!(
            description.availability,
            EndpointAvailability::Available { .. }
        ) {
            return Err(format!("{id} startup failed: {:?}", description.availability).into());
        }
        let expected = if id == "claude-local" {
            ProviderTransport::LocalProtocol
        } else {
            ProviderTransport::StdioAcp
        };
        assert!(description.channels.iter().any(|channel| matches!(
            channel, ChannelDescription::ExternalProvider { transport, .. } if *transport == expected
        )), "{id} must publish {expected:?}");
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn direct_claude_and_enrolled_antigravity_are_available_across_restart() -> HostResult<()> {
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    let directory = tempfile::tempdir_in("/tmp")?;
    let home = directory.path().canonicalize()?;
    let node = node_test_fixture::node_executable()?;
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../providers/claude-sdk/fake-sdk.ts")
        .canonicalize()?;
    std::fs::write(
        home.join("package.json"),
        json!({"name": "@anthropic-ai/claude-agent-sdk", "version": "0.3.341"}).to_string(),
    )?;
    std::fs::write(
        home.join("sdk.mjs"),
        format!("export * from {};", json!(fixture)),
    )?;
    let mut options = crate::Arguments::try_parse_from([
        "host",
        "--run-directory",
        home.to_str().ok_or("fixture path")?,
        "--antigravity-acp-executable",
        node.to_str().ok_or("node path")?,
        "--antigravity-acp-arguments",
        &node_test_fixture::fixture_program("antigravity-acp-agent.ts")
            .display()
            .to_string(),
        "--antigravity-acp-arguments",
        "reactive",
        "--antigravity-acp-arguments",
        &home.join("antigravity.json").display().to_string(),
        "--antigravity-acp-arguments",
        "http-mcp",
        "--claude-sdk-path",
        home.to_str().ok_or("SDK directory")?,
    ])?
    .validate(&home, None)?;
    options.run.push("run");
    let clock: Arc<dyn RuntimeClock> = Arc::new(router_clock::ManualClock::new(
        "2030-03-17T17:48:55Z".parse()?,
    ));
    Box::pin(check_provider_startup(&options, clock.clone())).await?;
    let enrollment = host_context::read_enrollment(&options)?;
    options.mode = LaunchMode::Resume;
    Box::pin(check_provider_startup(&options, clock)).await?;
    if host_context::read_enrollment(&options)? != enrollment {
        return Err("restart changed enrollment".into());
    }
    Ok(())
}

async fn call(
    manifest: &ServiceManifest,
    token: Option<&str>,
    expect_error: bool,
    name: &str,
    arguments: Value,
) -> HostResult<Value> {
    let frame = json!({
        "jsonrpc":"2.0","id":1,"method":"tools/call",
        "params":{"name":name,"arguments":arguments}
    });
    let mut request = reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .build()?
        .post(&manifest.mcp.session.url)
        .header("Accept", "application/json, text/event-stream")
        .header("MCP-Protocol-Version", "2025-11-25")
        .json(&frame);
    if let Some(value) = token {
        request = request.bearer_auth(value);
    }
    let body = request.send().await?.error_for_status()?.text().await?;
    let result: Value = serde_json::from_str(&body)?;
    let reply = &result["result"];
    if expect_error {
        if reply["isError"] != true {
            return Err(format!("expected {name} to be refused").into());
        }
    } else if reply["isError"] != false {
        let failure = &reply["structuredContent"];
        return Err(format!(
            "{name} refused (kind={}, stage={}, effect={}, message={}, reason={})",
            failure["kind"],
            failure["stage"],
            failure["effect"],
            failure["message"],
            failure["reason"]
        )
        .into());
    }
    Ok(reply["structuredContent"].clone())
}

async fn registered_sessions(central: &LocalCentral) -> HostResult<Vec<Vec<SqlValue>>> {
    let owner = central.host.central(&central.organization).await?;
    Ok(owner
        .runtime()
        .statement_host()
        .read(sessions::session_records())
        .await?
        .rows)
}

async fn run_lifetime(
    options: &LaunchOptions,
    clock: Arc<dyn RuntimeClock>,
    target: Option<&Value>,
) -> HostResult<Value> {
    host_context::prepare_directory(options)?;
    let previous = match options.mode {
        LaunchMode::Fresh => None,
        LaunchMode::Resume => Some(host_context::read_enrollment(options)?),
    };
    let central = LocalCentral::start(&options.run, clock.clone()).await?;
    let (binding, _) = launch_provider(options).await?;
    let (runtime, context) = Box::pin(start_runtime(
        options, &central, clock, binding, None, previous,
    ))
    .await?;
    context.publish()?;
    let manifest: ServiceManifest = serde_json::from_reader(std::fs::File::open(
        options.run.join("agent-communication/service.json"),
    )?)?;
    let endpoint = json!({"serviceId":manifest.service_id,"endpointId":"cursor-local"});
    let parent = json!({"endpoint":endpoint,"sessionId":PARENT});
    let token = InteractiveSessionTokenFiles::new(options.router_root())
        .read(PARENT)?
        .ok_or("missing parent bearer")?;
    let cwd = options.run.join("agent-workspace");
    let child = if let Some(child) = target {
        let operation = "019f0000-0000-7000-8000-000000000103";
        let load = json!({
            "operationId":operation,"target":child,"requestedBy":parent,"approver":parent,
            "workingDirectory":cwd,"access":"write-restricted","timeoutSeconds":15
        });
        call(&manifest, Some(&token), false, "conversation_load", load).await?;
        let waited = call(
            &manifest,
            Some(&token),
            false,
            "conversation_operation_wait",
            json!({"operationId":operation,"timeoutSeconds":15}),
        )
        .await?;
        let settlement = &waited["output"]["settlement"];
        assert_eq!(settlement["kind"], "loaded");
        assert_eq!(&settlement["target"], child);
        child.clone()
    } else {
        let unadmitted = json!({"endpoint":endpoint,"sessionId":"route-a-unadmitted"});
        let create = |operation: &str, actor: &Value| {
            json!({
                "operationId":operation,"endpoint":endpoint,"createdBy":actor,"approver":actor,
                "workingDirectory":cwd,"access":"write-restricted","mode":"plan","timeoutSeconds":15
            })
        };
        let before = registered_sessions(&central).await?;
        let refusal = call(
            &manifest,
            None,
            true,
            "conversation_create",
            create("019f0000-0000-7000-8000-000000000101", &unadmitted),
        )
        .await?;
        assert_eq!(refusal["kind"], "authenticationRequired");
        assert_eq!(refusal["stage"], "validation");
        assert_eq!(refusal["effect"], "none");
        assert_eq!(registered_sessions(&central).await?, before);
        let created = call(
            &manifest,
            None,
            false,
            "conversation_create",
            create("019f0000-0000-7000-8000-000000000102", &parent),
        )
        .await?;
        assert_eq!(created["kind"], "created");
        assert_eq!(created["target"]["endpoint"], endpoint);
        let bearer_created = call(
            &manifest,
            Some(&token),
            false,
            "conversation_create",
            create("019f0000-0000-7000-8000-000000000104", &parent),
        )
        .await?;
        assert_eq!(bearer_created["kind"], "created");
        assert_eq!(bearer_created["target"]["endpoint"], endpoint);
        assert_ne!(
            bearer_created["target"]["sessionId"],
            created["target"]["sessionId"]
        );
        created["target"].clone()
    };
    let rows = registered_sessions(&central).await?;
    let child_id = child["sessionId"]
        .as_str()
        .ok_or("child has no session id")?;
    assert_ne!(child_id, PARENT);
    let receipt: Value = serde_json::from_reader(std::fs::File::open(
        options.run.join("cursor-session.json"),
    )?)?;
    if target.is_some() {
        assert_eq!(receipt["restores"][0]["method"], "session/load");
        assert_eq!(receipt["restores"][0]["sessionId"], child_id);
    } else {
        assert_eq!(receipt["sessions"][0]["sessionId"], child_id);
        assert_eq!(receipt["modeRequests"][0]["value"], "plan");
    }
    for id in [PARENT, child_id] {
        assert_eq!(
            rows.iter()
                .filter(|row| row.get(2) == Some(&SqlValue::Text(id.into())))
                .count(),
            1
        );
    }
    runtime.shutdown().await?;
    central.close().await?;
    Ok(child)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_create_and_child_load_survive_central_and_host_restart() -> HostResult<()> {
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    let directory = tempfile::tempdir()?;
    let run = directory.path().canonicalize()?.join("r");
    let mut options = LaunchOptions {
        mode: LaunchMode::Fresh,
        admit_directory: None,
        claude: None,
        antigravity: None,
        codex_executable: None,
        cursor: Some(ProviderCommand {
            executable: node_test_fixture::node_executable()?,
            arguments: vec![
                node_test_fixture::fixture_program("permission-mode-agent.ts")
                    .display()
                    .to_string(),
                run.join("cursor-session.json").display().to_string(),
                "cursor".into(),
                "no-directories".into(),
                "advertise-restore".into(),
            ],
        }),
        run,
        proxy: None,
    };
    let clock: Arc<dyn RuntimeClock> = Arc::new(router_clock::ManualClock::new(
        "2030-03-17T17:48:55Z".parse()?,
    ));
    let target = Box::pin(run_lifetime(&options, clock.clone(), None)).await?;
    let files = InteractiveSessionTokenFiles::new(options.router_root());
    let first = files.read(PARENT)?.ok_or("missing persisted bearer")?;
    let enrollment = host_context::read_enrollment(&options)?;
    options.mode = LaunchMode::Resume;
    let loaded = Box::pin(run_lifetime(&options, clock, Some(&target))).await?;
    if loaded != target
        || host_context::read_enrollment(&options)? != enrollment
        || !files.read(PARENT)?.is_some_and(|second| second == first)
    {
        return Err("restart changed child, enrollment or parent bearer".into());
    }
    Ok(())
}
