//! T-0257 Proof #8: after a Router restart, Mac A reconnects with no live run for the
//! sleeping parent; Central re-offers the unread approval and Mac A wakes the parent.

use std::sync::Arc;

use acp_client_runtime::{McpHttpServer, ProviderModelPicker};
use codex_router_host::{
    CompositeApprovalNoticeTestConfig, ExternalProviderRuntime, ExternalProviderSupervisor,
    composite_approval_notice_delivery_port_for_test,
};
use switchboard_central_link::DialAddress;
use switchboard_message_system::{CloseReport, test_support::KnownRecipient};

use super::fixture::{TwoMacRemoteCreateStack, claude_binding, peer_launch};
use super::parent_approval_support::notices_answered;
use super::parent_notice_wake_cases::sleeping_parent;

#[tokio::test]
async fn after_a_router_restart_reconnecting_central_offers_unread_approval_and_wakes_the_sleeping_parent()
 {
    let stack = TwoMacRemoteCreateStack::start().await;
    let (_parent, local, mut holder, child) = sleeping_parent(&stack).await;
    let TwoMacRemoteCreateStack {
        clock,
        central,
        signin,
        mut mac_a,
        mac_b,
        workspace_a,
    } = stack;

    // Shut down Mac A (simulating a Router restart) while keeping its router_root, store,
    // credentials, and Central intact.
    mac_a.supervisor.shutdown().await.unwrap();
    assert_eq!(mac_a.mac.system.close().await, CloseReport::Closed);

    // While Mac A is down, helper raises an approval. Central retains it as unread debt.
    let request = holder.raise(&child, 1).await;

    // Restart Mac A with a fresh supervisor and message system over the same store and
    // credentials (no live run for the parent).
    let restarted_capture = mac_a.root.path().join("restarted-acp-capture.jsonl");
    let restarted_tap_path = mac_a.root.path().join("restarted-prompts.sock");
    let tap = tokio::net::UnixListener::bind(&restarted_tap_path).unwrap();
    let mcp_session_url = format!("http://{}/mcp/session", mac_a.mcp_addr);
    let runtime = ExternalProviderRuntime::initialize_with_mcp_http(
        peer_launch(&restarted_capture, &restarted_tap_path),
        ProviderModelPicker::Standard,
        vec![McpHttpServer::new("router-session", mcp_session_url)],
        Arc::new(acp_provider_adapters::ClaudeAcpBehavior::new(
            acp_provider_adapters::ClaudeSkillSource::Annotated,
        )),
        clock.clone(),
    )
    .await
    .unwrap();
    let binding = claude_binding(
        "019c0000-0000-7000-8000-00000000a101",
        "019c0000-0000-7000-8000-00000000e099",
    );
    let hub = Arc::new(switchboard_session_events::ProviderSessionEventHub::new(
        clock.clone(),
        Arc::new(collaboration_service::StoreRegistrationScopeLookup::new(
            Arc::new(switchboard_session_store::SharedSessionStore::new(
                mac_a.store.clone(),
            )),
        )),
    ));
    let restarted_supervisor = Arc::new(
        ExternalProviderSupervisor::new_with_mcp_tokens_for_test(
            vec![runtime.into_binding(binding)],
            mac_a.store.clone(),
            hub,
            clock.clone(),
            mac_a.mcp_tokens.clone(),
        )
        .unwrap(),
    );
    let credentials_slot = Arc::new(std::sync::OnceLock::new());
    let _ = credentials_slot.set(mac_a.credentials.clone());
    let restarted_notice_port =
        composite_approval_notice_delivery_port_for_test(CompositeApprovalNoticeTestConfig {
            machine: mac_a.machine_id.clone(),
            credentials: credentials_slot,
            supervisor: restarted_supervisor.clone(),
            store: Arc::downgrade(&mac_a.store),
            ownership: mac_a.ownership.clone(),
            pauses: None,
            codex: None,
            claude_registry_dir: mac_a.peer_registry_dir.clone(),
            claude_writer: Some(mac_a.claude_writer.clone()),
            fallback: None,
        })
        .unwrap();
    let dial = DialAddress::test_loopback(
        &mac_a
            .wire
            .dial_url(&central.url(central.organization_id.as_str())),
    )
    .unwrap();
    mac_a.mac = mac_a
        .enrolled
        .start_with_events(
            dial,
            clock.clone(),
            Arc::new(KnownRecipient(mac_a.enrolled.address.session_id.clone())),
            move |events| events.with_approval_notice_delivery(restarted_notice_port),
        )
        .await;
    restarted_supervisor.require_central_start_authority_for_test(
        mac_a.store.clone(),
        mac_a.mac.system.central_calls(),
        mac_a.custody.clone(),
        mac_a.credentials.clone(),
        mac_a.root.path(),
    );
    restarted_supervisor
        .start_central_registration_reconciliation_for_test(mac_a.mac.system.status())
        .await;
    mac_a.supervisor = restarted_supervisor;
    let stack = TwoMacRemoteCreateStack {
        clock,
        central,
        signin,
        mac_a,
        mac_b,
        workspace_a,
    };

    // On reconnect, Central offers the unread approval; restarted Mac A wakes the sleeping
    // parent and prompts it once with the request id.
    notices_answered(&stack, 1).await;
    let (stream, _) = tap.accept().await.unwrap();
    let mut reader = tokio::io::BufReader::new(stream);
    let mut line = String::new();
    tokio::io::AsyncBufReadExt::read_line(&mut reader, &mut line)
        .await
        .unwrap();
    let reported: serde_json::Value = serde_json::from_str(&line).unwrap();
    assert_eq!(reported["sessionId"].as_str(), Some(local.as_str()));
    assert!(
        reported["text"]
            .as_str()
            .unwrap()
            .contains(request.as_str())
    );
    let mut stream = reader.into_inner();
    tokio::io::AsyncWriteExt::write_all(&mut stream, b"release\n")
        .await
        .unwrap();

    drop(holder);
    stack.close().await;
}
