//! The installation's peer is decoded through the actual service socket.
use super::scripted_api::{SCRIPTED_SERVICE_ID, ScriptedApi};
use collaboration_client::CollaborationClient;
use serde_json::json;

#[tokio::test]
async fn installation_show_decodes_the_authoritative_peer() {
    let peer = uuid::Uuid::now_v7().to_string();
    let identity =
        json!({"serviceId":SCRIPTED_SERVICE_ID,"machineLabel":"fixture-host","peerId":peer});
    let (api, mut calls) = ScriptedApi::start().unwrap();
    let client = CollaborationClient::connect(api.directory(), "installation-peer", "1")
        .await
        .unwrap();
    let answer = async {
        let call = calls.next().await.unwrap();
        assert_eq!(call.tool, "installation_show");
        call.succeed(identity);
    };
    let (result, ()) = tokio::join!(client.installation_show(), answer);
    assert_eq!(result.unwrap().peer_id.as_str(), peer);
}

/// The programs are updated first and the Router is restarted later. Only "unknown tool"
/// means an older Router; any other refusal is not an answer.
#[tokio::test]
async fn a_router_that_does_not_know_account_servers_has_every_session_on_the_shared_one() {
    use collaboration_protocol::{
        CodexSessionServer, CodexSessionServerPurpose, CodexSessionServerRequest,
    };
    let unknown = json!({"code":-32602,"message":"tool not found"});
    let refused = json!({"code":-32602,"message":"invalid","data":{"kind":"protocolViolation"}});
    for (error, is_older_router) in [(unknown, true), (refused, false)] {
        let (api, mut calls) = ScriptedApi::start().unwrap();
        let client = CollaborationClient::connect(api.directory(), "older-router", "1")
            .await
            .unwrap();
        let request = CodexSessionServerRequest {
            session_id: "a-session".to_owned().try_into().unwrap(),
            purpose: CodexSessionServerPurpose::Observe,
        };
        let answer = async {
            let call = calls.next().await.unwrap();
            assert_eq!(call.tool, "codex_session_server");
            call.reject(error);
        };
        let (server, ()) = tokio::join!(client.codex_session_server(request), answer);
        let shared = matches!(server, Ok(CodexSessionServer::Shared));
        assert_eq!(
            (shared, server.is_err()),
            (is_older_router, !is_older_router)
        );
    }
}
