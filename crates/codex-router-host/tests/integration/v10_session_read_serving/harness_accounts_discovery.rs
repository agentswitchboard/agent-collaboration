//! Use the normal V10 operator create and Central registration, with a managed Claude worker.
use super::*;
use central_storage::{SqlValue, Statement};
use std::{fs, os::unix::fs::PermissionsExt, time::Duration};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfile, AccountProfileId, AccountProfileStorePort,
    CreditUsagePolicy, HarnessAuthMethod, PrincipalSlotId, ProfileAdminStatus,
    WorkspaceSkillBundle, WorkspaceSkillFile, WorkspaceSkillSpec,
};
use switchboard_account_store::{AccountStore, HARNESS_ACCOUNTS_DATABASE};
use switchboard_workspace_extensions::skill_projection::{
    sync_workspace_bundle, workspace_skill_bundle_digest,
};

async fn seed_account_and_skill(root: &Path) {
    let store = AccountStore::open(&root.join(HARNESS_ACCOUNTS_DATABASE))
        .await
        .expect("account store");
    store
        .save_profile(&AccountProfile {
            profile_id: AccountProfileId::new_v7(1, [7; 10]),
            label: "discovery".to_owned().try_into().expect("label"),
            harness: AccountHarnessKind::Claude,
            owner_person_id: OWNER.parse().expect("owner"),
            auth_method: HarnessAuthMethod::OAuth,
            local_principal_digest: None,
            principal_slot_id: Some(PrincipalSlotId::new_v7(1, [3; 10])),
            admin_status: ProfileAdminStatus::Enabled,
            credit_usage_policy: CreditUsagePolicy::Disallow,
            weekly_quota_floor_bps: None,
            created_at_ms: 1,
            updated_at_ms: 1,
        })
        .await
        .expect("profile");
    store.close().await.expect("close store");
    let skills = vec![WorkspaceSkillSpec {
        name: "review".into(),
        relative_files: vec![WorkspaceSkillFile {
            path: "SKILL.md".into(),
            content: "# Review".into(),
        }],
    }];
    let bundle = WorkspaceSkillBundle {
        revision: 1,
        expected_digest: workspace_skill_bundle_digest(&skills).expect("digest"),
        skills,
    };
    sync_workspace_bundle(
        root,
        &SESSION_WORKSPACE.parse().expect("workspace"),
        &bundle,
    )
    .expect("machine copy");
}

fn agent(root: &Path) -> (codex_router_host::ExternalProviderStartup, PathBuf) {
    let claude = root.join("claude");
    fs::write(
        &claude,
        format!(
            r#"#!/bin/sh
[ "$#" = 3 ] && [ "$*" = "auth status --json" ] || exit 2
case "$CLAUDE_CONFIG_DIR" in '{}/accounts/claude/'*/config) ;; *) exit 2 ;; esac
echo '{{"loggedIn":true,"authMethod":"claudeai","apiProvider":"firstParty","orgId":"fixture"}}'
"#,
            root.display()
        ),
    )
    .expect("status fixture");
    fs::set_permissions(&claude, fs::Permissions::from_mode(0o700)).expect("private program");
    let program = root.join("commands.ts");
    fs::write(&program,r#"
import {createInterface} from 'node:readline';
const send = value => process.stdout.write(JSON.stringify(value)+"\n");
for await(const line of createInterface({input:process.stdin})){
    const {method,id}=JSON.parse(line);
    if (id===undefined) continue;
    const answer=result=>send({jsonrpc:"2.0",id,result});
    if(method==="initialize") answer({protocolVersion:1,agentCapabilities:{loadSession:true},agentInfo:{name:"fixture",version:"1"}});
    else if(method==="session/new"){
        const sessionId="early-commands";
        answer({sessionId});
        send({jsonrpc:"2.0",method:"session/update",params:{sessionId,update:{sessionUpdate:"available_commands_update",availableCommands:[{name:"switchboard:review",description:"Review"}]}}});
    }else if(method==="session/close"||method==="session/set_mode")answer({});
    else send({jsonrpc:"2.0",id,error:{code:-32601,message:"unknown method"}});
}
"#).expect("ACP fixture");
    let mut binding = codex_router_host::ExternalProviderLaunchBinding::claude(
        node_test_fixture::node_executable().expect("node"),
        vec![program.display().to_string()],
    )
    .expect("Claude binding");
    binding
        .launch
        .environment
        .push(("PATH".into(), format!("{}:/usr/bin:/bin", root.display())));
    (
        codex_router_host::ExternalProviderStartup::Launch(binding),
        claude,
    )
}

/// The publisher combines changes for this long. Its first two retries are not longer.
const PUBLISHER_TIMER: Duration = Duration::from_secs(2);

/// Far more clock time than a publication needs when Central answers.
const PUBLISHER_BUDGET: Duration = Duration::from_secs(40);

/// Move the clock only when a task waits on a timer as short as the publisher's.
/// While Central's answer is on its way no such timer runs, however slow the machine is,
/// so the test neither spends the call's deadline nor gives up on it.
fn advance_a_waiting_publisher(clock: &ManualClock) {
    let now = clock.monotonic_now();
    let waiting = clock.active_waits().into_iter().any(|wait| {
        wait.deadline > now
            && wait.first_polled_at.is_some_and(|start| {
                wait.deadline.saturating_duration_since(start) <= PUBLISHER_TIMER
            })
    });
    if waiting {
        clock.advance(PUBLISHER_TIMER).expect("publisher timer");
    }
}

#[tokio::test]
async fn commands_sent_before_account_placement_appear_in_the_next_snapshot() {
    let clock = Arc::new(ManualClock::new(EPOCH.parse().expect("clock")));
    let central = central_with_ticket_key(clock.clone()).await;
    let root = tempfile::Builder::new()
        .prefix("cmd-")
        .tempdir_in("/tmp")
        .expect("short root");
    fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700)).expect("private root");
    let (enrolled, machine) = enroll_mac(
        &central,
        root.path(),
        clock.clone(),
        Some(OWNER.parse().expect("owner")),
    )
    .await;
    let mut stack = V10Stack::prepare(
        Exposure::LoopbackOnly,
        StackSessions::Saved,
        clock.clone(),
        central,
        root,
        enrolled,
        machine,
    )
    .await;
    seed_account_and_skill(&stack.router_root).await;
    let (launch, cli) = agent(&stack.router_root);
    let fixture = message_system_fixture(stack.enrolled.clone(), stack.link.clone(), clock.clone())
        .with_account_executables(cli, stack.router_root.join("unused-agy"));
    let runtime = CollaborationRuntime::start_authenticated_account_providers_fixture(
        CollaborationRuntimeInputs {
            mcp_stdio_bridge: None,
            directory: stack.collaboration.clone(),
            codex_home: stack.router_root.join("codex"),
            backend_socket: stack.router_root.join("b.sock"),
            mcp_bind: stack.mcp_bind,
            native_schema: None,
            peer_registry_directory: Some(stack.router_root.join("peers")),
            remote_control_server_name: None,
            owner_human_id: Some(stack.owner_human.clone()),
        },
        vec![launch],
        MessageSystemTestStart {
            router_root: stack.router_root.clone(),
            message_system: fixture,
            local_owner_proofs: stack.proofs.verifier(),
            tailscale: None,
            session_key_custody: Some(stack.session_key_custody.clone()),
        },
        clock.clone(),
    )
    .await
    .expect("account Host");
    runtime
        .harness_accounts()
        .expect("accounts")
        .hold_create_until_commands_for_test();
    stack.runtime = Some(runtime);
    let org = stack
        .central
        .host
        .central(&stack.central.organization_id)
        .await
        .expect("organization");
    let rows = || {
        org.runtime().statement_host().read(Statement{
        sql:"SELECT snapshot_json FROM machine_harness_snapshots WHERE machine_id=? AND harness='claude'",
        args:vec![SqlValue::Text(stack.machine.as_str().into())]})
    };
    let publish_by = clock.monotonic_now() + PUBLISHER_BUDGET;
    loop {
        let page = rows().await.expect("bootstrap snapshot");
        if let Some(SqlValue::Text(body)) = page.rows.first().and_then(|row| row.first())
            && body.contains("unchecked")
            && body.contains("review")
        {
            break;
        }
        assert!(
            clock.monotonic_now() < publish_by,
            "bootstrap projection was never published"
        );
        advance_a_waiting_publisher(&clock);
    }
    let operation = "019f0000-0000-7000-8000-00000000df01";
    let target = super::super::live_session::create_live_session(&stack, operation).await;
    let publish_by = clock.monotonic_now() + PUBLISHER_BUDGET;
    let mut matched = false;
    while !matched {
        assert!(
            clock.monotonic_now() < publish_by,
            "early command list did not reach the registered workspace"
        );
        advance_a_waiting_publisher(&clock);
        let page = rows().await.expect("updated snapshot");
        if let Some(SqlValue::Text(body)) = page.rows.first().and_then(|row| row.first()) {
            let snapshot: central_link_protocol::person_link_rpc::MachineHarnessSnapshotWire =
                serde_json::from_str(body).expect("snapshot");
            matched=snapshot.profiles.iter().flat_map(|p|&p.extension_discoveries).any(|entry|
                entry.workspace_id.as_str()==SESSION_WORKSPACE&&entry.discovered_skill_names==["review"]&&entry.missing_skill_names.is_empty()
                &&entry.discovery_status==central_link_protocol::person_link_rpc::ExtensionDiscoveryStatusWire::Matched);
        }
    }
    let path = stack.collaboration.join("provider-operations.sqlite");
    let operation =
        collaboration_protocol::OperationId::try_from(operation.to_owned()).expect("operation");
    let records = || async {
        let mut db = switchboard_session_store::ProviderOperationStore::open(&path)
            .await
            .expect("reopen provider database");
        let create = db
            .inspect(&operation)
            .await
            .expect("inspect")
            .expect("saved create");
        let session = db
            .session_record(&target)
            .await
            .expect("session")
            .expect("saved session");
        let registration = db
            .provider_registration_state(&target)
            .await
            .expect("registration")
            .expect("saved registration");
        let pin = db
            .account_profile_pin(&target)
            .await
            .expect("pin")
            .expect("saved account pin");
        db.close().await.expect("close reader");
        (create, session, registration, pin)
    };
    let before = records().await;
    let stopped = stack.runtime.take().expect("running Host").shutdown().await;
    // Read back even on a failed stop so ownership and data loss are distinct failures.
    let after = records().await;
    assert_eq!(before, after, "managed session records changed on shutdown");
    eprintln!("create, session, registration and account pin survived shutdown");
    stopped.expect("runtime stops");
    stack.central.close().await.expect("stop Central");
}
