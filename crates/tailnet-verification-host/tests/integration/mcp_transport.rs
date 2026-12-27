use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use axum::{
    Json, Router,
    body::Bytes,
    extract::State,
    http::{HeaderMap, StatusCode},
    routing::post,
};
use codex_router_tailnet_verification_host::host_plan::HttpsEndpoint;
use codex_router_tailnet_verification_host::mcp_boundary_probes::{
    observe_http_boundary, observe_tailscale_untrusted_call,
};
use codex_router_tailnet_verification_host::mcp_observation::{
    LocalTarget, LoopbackEndpoint, ProbeHeaders, http_post, observe_local_inventory, rpc_result,
};
use serde_json::{Value, json};

#[derive(Clone)]
struct AuthorityFixture {
    authority: Option<String>,
    local_origin: String,
    enforce: bool,
    refuse_bearerless: bool,
    bearerless_http_status: StatusCode,
    requests: Arc<AtomicUsize>,
}

async fn mcp_response(
    State(fixture): State<AuthorityFixture>,
    headers: HeaderMap,
    body: Bytes,
) -> (StatusCode, Json<Value>) {
    fixture.requests.fetch_add(1, Ordering::Relaxed);
    let payload: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let host = headers
        .get("host")
        .and_then(|value| value.to_str().ok())
        .unwrap_or_default();
    let origin = headers.get("origin").and_then(|value| value.to_str().ok());
    let tool_name = payload.pointer("/params/name").and_then(Value::as_str);
    let inventory = tool_name == Some("endpoints_list");
    let untrusted_session_tool = matches!(tool_name, Some("approval_list" | "conversation_create"));
    let allowed_host = host.starts_with("127.0.0.1:")
        || fixture.authority.as_deref().is_some_and(|authority| {
            host == authority || authority.strip_suffix(":443") == Some(host)
        });
    let mut status = StatusCode::OK;
    if payload.get("jsonrpc") != Some(&json!("2.0"))
        || payload.get("id") != Some(&json!(1))
        || !(payload.get("method") == Some(&json!("tools/list"))
            || (payload.get("method") == Some(&json!("tools/call"))
                && (inventory || untrusted_session_tool)))
    {
        status = StatusCode::BAD_REQUEST;
    }
    if (inventory && fixture.authority.as_deref() != Some(host))
        || (fixture.enforce
            && (!allowed_host || origin.is_some_and(|origin| origin != fixture.local_origin)))
    {
        status = StatusCode::FORBIDDEN;
    }
    if status == StatusCode::OK && untrusted_session_tool && fixture.refuse_bearerless {
        status = fixture.bearerless_http_status;
    }
    let result = if inventory {
        json!({"structuredContent":{"serviceEpoch":"epoch","endpoints":[{"endpoint":{"serviceId":"destination","endpointId":"codex-local"},"availability":{"state":"available"},"channels":[{"kind":"nativeCodex","generation":{"serviceEpoch":"epoch","generation":1}}]}]}})
    } else if untrusted_session_tool {
        if fixture.refuse_bearerless {
            json!({
                "isError": true,
                "structuredContent": {
                    "kind": "authenticationRequired",
                    "stage": "authentication",
                    "effect": "none",
                    "message": "bearer token required"
                }
            })
        } else {
            json!({"isError": false, "structuredContent": {"kind": "returned", "value": {"kind": "page", "items": []}}})
        }
    } else {
        json!({"tools":[]})
    };
    (
        status,
        Json(json!({"jsonrpc":"2.0","id":1,"result":result})),
    )
}

async fn exercise_boundary(
    remote_port: u16,
    enforce: bool,
    local_accepts_admitted: bool,
    refuse_bearerless: bool,
    bearerless_http_status: StatusCode,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let local_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let local_port = local_listener.local_addr()?.port();
    let tailscale_listener = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await?;
    let tailscale_port = tailscale_listener.local_addr()?.port();
    let local_requests = Arc::new(AtomicUsize::new(0));
    let tailscale_requests = Arc::new(AtomicUsize::new(0));
    let authority = format!("node.tail.ts.net:{remote_port}");

    let local_app = Router::new()
        .route("/mcp/session", post(mcp_response))
        .route("/mcp/coordination", post(mcp_response))
        .with_state(AuthorityFixture {
            authority: None,
            local_origin: format!("http://127.0.0.1:{local_port}"),
            enforce,
            refuse_bearerless: !local_accepts_admitted,
            bearerless_http_status: StatusCode::OK,
            requests: Arc::clone(&local_requests),
        });
    let tailscale_app = Router::new()
        .route("/mcp/session", post(mcp_response))
        .route("/mcp/coordination", post(mcp_response))
        .with_state(AuthorityFixture {
            authority: Some(authority.clone()),
            local_origin: format!("http://127.0.0.1:{tailscale_port}"),
            enforce,
            refuse_bearerless,
            bearerless_http_status,
            requests: Arc::clone(&tailscale_requests),
        });

    let (stop_local, stopped_local) = tokio::sync::oneshot::channel();
    let (stop_tailscale, stopped_tailscale) = tokio::sync::oneshot::channel();
    let local_server = tokio::spawn(async move {
        axum::serve(local_listener, local_app)
            .with_graceful_shutdown(async {
                let _ = stopped_local.await;
            })
            .await
    });
    let tailscale_server = tokio::spawn(async move {
        axum::serve(tailscale_listener, tailscale_app)
            .with_graceful_shutdown(async {
                let _ = stopped_tailscale.await;
            })
            .await
    });

    let result = tokio::task::spawn_blocking(
        move || -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
            let local =
                LoopbackEndpoint::parse(format!("http://127.0.0.1:{local_port}/mcp/session"))?;
            let tailscale =
                LoopbackEndpoint::parse(format!("http://127.0.0.1:{tailscale_port}/mcp/session"))?;
            let remote = HttpsEndpoint {
                url: format!("https://{authority}/mcp/session"),
            };
            let observed = observe_http_boundary(&local, &tailscale, &remote);
            if !enforce {
                assert!(
                    observed.is_err(),
                    "permissive listener must fail the boundary proof"
                );
                return Ok(());
            }
            let statuses = observed?;
            assert_eq!(
                statuses.pointer("/local/proxyAuthorityRefused"),
                Some(&json!(403))
            );
            assert_eq!(
                statuses.pointer("/local/existingLoopbackOrigin"),
                Some(&json!(200))
            );
            assert_eq!(statuses.pointer("/local/foreignOrigin"), Some(&json!(403)));
            assert_eq!(
                statuses.pointer("/tailscale/proxyAuthorityControl"),
                Some(&json!(200))
            );
            assert_eq!(
                statuses.pointer("/tailscale/tailnetOrigin"),
                Some(&json!(403))
            );
            assert_eq!(statuses.pointer("/tailscale/wrongPort"), Some(&json!(403)));
            assert_eq!(
                statuses.pointer("/tailscale/missingPort"),
                Some(&json!(if remote_port == 443 { 200 } else { 403 }))
            );
            let inventory = observe_local_inventory(&tailscale, &remote, ("destination", "epoch"))?;
            assert_eq!(inventory.get("serviceEpoch"), Some(&json!("epoch")));
            assert!(
                observe_tailscale_untrusted_call(&local, &tailscale, &remote, "destination", "")
                    .is_err(),
                "empty admitted_session_id must be rejected"
            );
            let untrusted = observe_tailscale_untrusted_call(
                &local,
                &tailscale,
                &remote,
                "destination",
                "019f0000-0000-7000-8000-00000000c999",
            );
            if local_accepts_admitted
                && refuse_bearerless
                && bearerless_http_status == StatusCode::OK
            {
                let record = untrusted?;
                assert_eq!(
                    record.pointer("/localAcceptance/accepted"),
                    Some(&json!(true))
                );
                assert_eq!(
                    record.pointer("/tailscaleProbes/proxyHost/approvalList/kind"),
                    Some(&json!("authenticationRequired"))
                );
                assert_eq!(
                    record.pointer("/tailscaleProbes/loopbackHost/conversationCreate/kind"),
                    Some(&json!("authenticationRequired"))
                );
            } else {
                assert!(
                    untrusted.is_err(),
                    "Tailscale probe must fail when local refuses, Tailscale accepts, or Tailscale returns 401/403"
                );
            }
            Ok(())
        },
    )
    .await?;

    let _ = stop_local.send(());
    let _ = stop_tailscale.send(());
    tokio::time::timeout(Duration::from_secs(5), local_server).await???;
    tokio::time::timeout(Duration::from_secs(5), tailscale_server).await???;
    result?;
    if enforce {
        assert_eq!(local_requests.load(Ordering::Relaxed), 8);
        let expected_tailscale = if !local_accepts_admitted {
            7
        } else if refuse_bearerless && bearerless_http_status == StatusCode::OK {
            11
        } else {
            9
        };
        assert_eq!(
            tailscale_requests.load(Ordering::Relaxed),
            expected_tailscale
        );
    }
    Ok(())
}

#[tokio::test]
async fn real_tcp_authority_and_origin_probes_match_original_fixture_contract()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // The probe client needs the TLS provider the driver's `main` installs first.
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    exercise_boundary(8443, true, true, true, StatusCode::OK).await?;
    exercise_boundary(443, true, true, true, StatusCode::OK).await?;
    exercise_boundary(8443, false, true, true, StatusCode::OK).await?;
    exercise_boundary(8443, true, true, false, StatusCode::OK).await?;
    exercise_boundary(8443, true, true, true, StatusCode::FORBIDDEN).await?;
    exercise_boundary(8443, true, true, true, StatusCode::UNAUTHORIZED).await?;
    exercise_boundary(8443, true, false, true, StatusCode::OK).await?;
    Ok(())
}

#[tokio::test]
#[expect(
    clippy::panic_in_result_fn,
    reason = "Assert the contract; propagate fixture errors."
)]
async fn real_unix_transport_reaches_literal_mcp_response()
-> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    // The probe client needs the TLS provider the driver's `main` installs first.
    switchboard_outbound_tls::install_post_quantum_tls_provider()?;
    let parent = if cfg!(target_os = "macos") {
        "/private/tmp"
    } else {
        "/tmp"
    };
    let root = tempfile::Builder::new()
        .prefix("2026-10-mcp-")
        .tempdir_in(parent)?;
    let socket = root.path().join("mcp.sock");
    let listener = tokio::net::UnixListener::bind(&socket)?;
    let fixture = AuthorityFixture {
        authority: None,
        local_origin: "unused".to_owned(),
        enforce: false,
        refuse_bearerless: true,
        bearerless_http_status: StatusCode::OK,
        requests: Arc::new(AtomicUsize::new(0)),
    };
    let application = Router::new()
        .route("/mcp/session", post(mcp_response))
        .with_state(fixture);
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let server = tokio::spawn(async move {
        axum::serve(listener, application)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
    });
    let result = tokio::task::spawn_blocking(
        move || -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
            Ok(rpc_result(http_post(
                LocalTarget::Unix(&socket),
                &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
                &ProbeHeaders::default(),
            )?)?)
        },
    )
    .await?;
    let _ = stop.send(());
    tokio::time::timeout(Duration::from_secs(5), server).await???;
    assert_eq!(result?, json!({"tools":[]}));
    Ok(())
}
