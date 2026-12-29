use super::*;
use crate::{launch_options::ProviderCommand, launch_provider, start_runtime};
use central_storage::SqlValue;
use collaboration_protocol::ServiceManifest;
use serde_json::Value;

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
    let (binding, _) = launch_provider(options)?;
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
