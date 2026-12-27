//! `/mcp/connectors` acts with a session's own rights at the workspace's Portal. The local
//! listener believes an admitted chat without a token everywhere else; here it does not.

use std::sync::Arc;

use central_link_protocol::WorkLinkEnrollment;
use collaboration_protocol::{EndpointId, EndpointRef, McpEndpoint, SessionId, SessionRef};
use collaboration_service::SessionMcpTokenRegistry;
use futures_util::future::BoxFuture;
use reqwest::{
    StatusCode,
    header::{ACCEPT, AUTHORIZATION, CONTENT_TYPE, HOST},
};
use serde_json::{Value, json};
use switchboard_connector_relay::{
    ConnectorPortal, ConnectorRelay, ConnectorRelayPorts, ConnectorSession, ConnectorSessions,
    MachineAccess, MachineAccessTokens, MintedToken, PortalExchange, PortalRequest, ProgressSink,
    SessionChanges, SessionConnectorTokens, SessionUnavailable, SignInRefusal,
};
use switchboard_message_system::machine_token_port::{MachineTokenRefusal, MachineTokenVersion};

use crate::api_test_harness::{
    ServedApi, TEST_PROTOCOL_VERSION, TEST_SERVICE_ID, api_config, test_identity,
};

/// Every owner behind the relay. A refused call must not reach one, and a list asks nobody.
struct AskedByNobody;

impl ConnectorSessions for AskedByNobody {
    fn find<'a>(
        &'a self,
        _: &'a SessionRef,
    ) -> BoxFuture<'a, Result<ConnectorSession, SessionUnavailable>> {
        panic!("no session is looked up")
    }

    fn changes(&self) -> BoxFuture<'_, Box<dyn SessionChanges>> {
        panic!("no session is watched")
    }
}

impl MachineAccessTokens for AskedByNobody {
    fn access<'a>(
        &'a self,
        _: &'a WorkLinkEnrollment,
        _: Option<MachineTokenVersion>,
    ) -> BoxFuture<'a, Result<MachineAccess, MachineTokenRefusal>> {
        panic!("no machine token is read")
    }
}

impl SessionConnectorTokens for AskedByNobody {
    fn mint<'a>(
        &'a self,
        _: &'a ConnectorSession,
        _: &'a MachineAccess,
    ) -> BoxFuture<'a, Result<MintedToken, SignInRefusal>> {
        panic!("no connector token is minted")
    }
}

impl ConnectorPortal for AskedByNobody {
    fn exchange<'a>(
        &'a self,
        _: PortalRequest<'a>,
        _: ProgressSink,
    ) -> BoxFuture<'a, PortalExchange> {
        panic!("the Portal is not called")
    }
}

async fn status(api: &ServedApi, headers: &[(&str, &str)], message: &Value) -> StatusCode {
    let mut request = reqwest::Client::new()
        .post(api.url(McpEndpoint::Connectors))
        .header(CONTENT_TYPE, "application/json")
        .header(ACCEPT, "application/json, text/event-stream")
        .header("mcp-protocol-version", TEST_PROTOCOL_VERSION)
        .json(message);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    request.send().await.expect("answer").status()
}

#[tokio::test]
async fn an_admitted_chat_without_its_token_reaches_no_connector_plain_or_proxied() {
    let directory = tempfile::tempdir().expect("tempdir");
    let session = |id: &str| SessionRef {
        endpoint: EndpointRef {
            service_id: TEST_SERVICE_ID.to_owned().try_into().expect("service"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint"),
        },
        session_id: SessionId::try_from(id.to_owned()).expect("session"),
    };
    let (chat, own_session) = (session("admitted-chat"), session("own-session"));
    let registry = Arc::new(SessionMcpTokenRegistry::new());
    let token = registry.mint_bound(own_session, None).expect("token");
    let bearer = format!("Bearer {}", token.bearer_token());
    registry.require_bearer_token(&chat);
    registry.admit_interactive_chat(&chat);
    let mut config = api_config(test_identity().build(), directory.path());
    config.mcp_token_authenticator = Some(registry);
    config.connectors = Some(ConnectorRelay::new(ConnectorRelayPorts {
        sessions: Arc::new(AskedByNobody),
        machine_tokens: Arc::new(AskedByNobody),
        session_tokens: Arc::new(AskedByNobody),
        portal: Arc::new(AskedByNobody),
        clock: Arc::new(router_clock::ManualClock::new(
            "2026-12-27T00:00:00Z".parse().expect("time"),
        )),
    }));
    let authority = crate::ProxyAuthority::new(
        "router.tailnet.ts.net".to_owned(),
        8443.try_into().expect("port"),
    )
    .expect("authority");
    let proxied_host = authority.authority();
    let plain = ServedApi::tcp(&config).await;
    let proxied =
        ServedApi::tcp_with_proxy_authority(&config, "127.0.0.1:0", None, Some(authority)).await;

    let list = json!({"jsonrpc": "2.0", "id": 1, "method": "tools/list", "params": {}});
    let call = json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {
        "name": "call_tool",
        "arguments": {"callerSessionId": chat.session_id, "name": "tracker__read"}
    }});
    let initialize = json!({"jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {
        "protocolVersion": TEST_PROTOCOL_VERSION, "capabilities": {},
        "clientInfo": {"name": "chat", "version": "1"}
    }});
    let own = (AUTHORIZATION.as_str(), bearer.as_str());
    let through_proxy = (HOST.as_str(), proxied_host.as_str());
    let forwarded = ("x-forwarded-for", "100.64.0.1");

    // The same chat is believed without a token on this listener's other endpoints.
    let (_, believed) = plain
        .post_to(
            McpEndpoint::Coordination,
            &json!({"jsonrpc": "2.0", "id": 4, "method": "tools/call", "params": {
                "name": "approval_list", "arguments": {"callerSessionId": chat.session_id}
            }}),
        )
        .await;
    assert_ne!(
        believed["result"]["structuredContent"]["kind"],
        "authenticationRequired"
    );
    for message in [&list, &call, &initialize] {
        assert_eq!(status(&plain, &[], message).await, StatusCode::UNAUTHORIZED);
        assert_eq!(
            status(&plain, &[forwarded], message).await,
            StatusCode::NOT_FOUND
        );
        for headers in [vec![], vec![through_proxy], vec![through_proxy, forwarded]] {
            assert_eq!(
                status(&proxied, &headers, message).await,
                StatusCode::NOT_FOUND
            );
        }
    }

    // A session's own token is what opens the endpoint, and only on this Mac's own listener.
    assert_eq!(status(&plain, &[own], &list).await, StatusCode::OK);
    assert_eq!(
        status(&plain, &[own, forwarded], &list).await,
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        status(&proxied, &[own, through_proxy], &list).await,
        StatusCode::NOT_FOUND
    );
    config.shutdown.cancel();
    plain.stop().await;
    proxied.stop().await;
}
