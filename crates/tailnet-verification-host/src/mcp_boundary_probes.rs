use serde_json::{Value, json};

use crate::driver_error::{DriverError, DriverResult};
use crate::host_plan::HttpsEndpoint;
use crate::mcp_observation::{
    HttpReply, LocalTarget, LoopbackEndpoint, ProbeHeaders, http_post, rpc_result, tool_payload,
};

fn run_boundary_probes(
    endpoint: &LoopbackEndpoint,
    probes: &[(&str, Option<String>, Option<String>, u16)],
) -> DriverResult<Value> {
    let mut statuses = serde_json::Map::new();
    for (name, origin, host_authority, expected) in probes {
        let response = http_post(
            LocalTarget::Loopback(endpoint),
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/list","params":{}}),
            &ProbeHeaders {
                origin: origin.clone(),
                host_authority: host_authority.clone(),
            },
        )?;
        if response.status != *expected {
            return Err(DriverError::Invalid("HTTP Host/Origin boundary failed"));
        }
        if *expected == 200 {
            rpc_result(response)?;
        }
        statuses.insert((*name).to_owned(), json!(*expected));
    }
    Ok(Value::Object(statuses))
}

pub fn observe_local_http_boundary(
    local: &LoopbackEndpoint,
    remote: &HttpsEndpoint,
) -> DriverResult<Value> {
    let parsed = remote.parsed()?;
    let port = parsed
        .port_or_known_default()
        .ok_or(DriverError::Invalid("remote port missing"))?;
    let authority = remote.authority()?;
    let probes = [
        ("loopbackControl", None, None, 200),
        ("existingLoopbackOrigin", Some(local.origin()?), None, 200),
        ("proxyAuthorityRefused", None, Some(authority.clone()), 403),
        (
            "wrongHost",
            None,
            Some(format!("unexpected.invalid:{port}")),
            403,
        ),
        (
            "proxyHttpOrigin",
            Some(format!("http://{authority}")),
            None,
            403,
        ),
        ("tailnetOrigin", Some(remote.origin()?), None, 403),
        (
            "foreignOrigin",
            Some("https://evil.example".to_owned()),
            None,
            403,
        ),
    ];
    run_boundary_probes(local, &probes)
}

pub fn observe_tailscale_http_boundary(
    tailscale: &LoopbackEndpoint,
    remote: &HttpsEndpoint,
) -> DriverResult<Value> {
    let parsed = remote.parsed()?;
    let port = parsed
        .port_or_known_default()
        .ok_or(DriverError::Invalid("remote port missing"))?;
    let wrong_port = if port == 65535 { 1 } else { port + 1 };
    let authority = remote.authority()?;
    let host = parsed
        .host_str()
        .ok_or(DriverError::Invalid("remote host missing"))?;
    let probes = [
        ("proxyAuthorityControl", None, Some(authority.clone()), 200),
        (
            "proxyHttpOrigin",
            Some(format!("http://{authority}")),
            Some(authority.clone()),
            403,
        ),
        (
            "tailnetOrigin",
            Some(remote.origin()?),
            Some(authority),
            403,
        ),
        (
            "wrongHost",
            None,
            Some(format!("unexpected.invalid:{port}")),
            403,
        ),
        ("wrongPort", None, Some(format!("{host}:{wrong_port}")), 403),
        (
            "missingPort",
            None,
            Some(host.to_owned()),
            if port == 443 { 200 } else { 403 },
        ),
    ];
    run_boundary_probes(tailscale, &probes)
}

pub fn observe_http_boundary(
    local: &LoopbackEndpoint,
    tailscale: &LoopbackEndpoint,
    remote: &HttpsEndpoint,
) -> DriverResult<Value> {
    Ok(json!({
        "local": observe_local_http_boundary(local, remote)?,
        "tailscale": observe_tailscale_http_boundary(tailscale, remote)?,
    }))
}

fn require_local_admitted_acceptance(reply: HttpReply) -> DriverResult<Value> {
    if reply.status != 200 {
        return Err(DriverError::Invalid(
            "local listener must accept admitted session call with HTTP 200",
        ));
    }
    let envelope: Value = serde_json::from_slice(&reply.body)?;
    let result = envelope
        .get("result")
        .filter(|value| value.is_object())
        .ok_or(DriverError::Invalid("local MCP result must be an object"))?;
    if result.get("isError") == Some(&Value::Bool(true)) {
        return Err(DriverError::Invalid(
            "local listener refused admitted_session_id; cannot falsify Tailscale refusal",
        ));
    }
    let structured = result
        .get("structuredContent")
        .filter(|value| value.is_object())
        .ok_or(DriverError::Invalid(
            "local acceptance structured content must be an object",
        ))?;
    let kind = structured
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind == "refused" || kind == "authenticationRequired" || kind == "sessionNotAdmitted" {
        return Err(DriverError::Invalid(
            "local listener refused admitted_session_id; cannot falsify Tailscale refusal",
        ));
    }
    Ok(json!({
        "httpStatus": 200,
        "accepted": true,
        "kind": kind,
    }))
}

fn require_bearerless_refusal(reply: HttpReply) -> DriverResult<Value> {
    if reply.status != 200 {
        return Err(DriverError::Invalid(
            "Tailscale bearerless call must return HTTP 200 MCP refusal (401/403 is not a pass)",
        ));
    }
    let envelope: Value = serde_json::from_slice(&reply.body)?;
    let result = envelope
        .get("result")
        .filter(|value| value.is_object())
        .ok_or(DriverError::Invalid("MCP result must be an object"))?;
    if result.get("isError") != Some(&Value::Bool(true)) {
        return Err(DriverError::Invalid(
            "Tailscale listener accepted bearerless session call",
        ));
    }
    let structured = result
        .get("structuredContent")
        .filter(|value| value.is_object())
        .ok_or(DriverError::Invalid(
            "refusal structured content must be an object",
        ))?;
    let kind = structured
        .get("kind")
        .and_then(Value::as_str)
        .ok_or(DriverError::Invalid("refusal kind absent"))?;
    let effect = structured
        .get("effect")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind != "authenticationRequired" || effect != "none" {
        return Err(DriverError::Invalid(
            "Tailscale bearerless call must refuse with authenticationRequired and effect none",
        ));
    }
    Ok(json!({
        "httpStatus": 200,
        "refused": true,
        "kind": kind,
        "effect": effect,
    }))
}

pub fn observe_tailscale_untrusted_call(
    local: &LoopbackEndpoint,
    tailscale: &LoopbackEndpoint,
    remote: &HttpsEndpoint,
    service_id: &str,
    admitted_session_id: &str,
) -> DriverResult<Value> {
    if admitted_session_id.is_empty() || admitted_session_id.contains('\0') {
        return Err(DriverError::Invalid(
            "admitted_session_id is required to prove local acceptance vs Tailscale refusal",
        ));
    }
    let authority = remote.authority()?;
    let local_coordination = local.with_path("/mcp/coordination")?;
    let tailscale_coordination = tailscale.with_path("/mcp/coordination")?;
    let approval_payload = tool_payload(
        "approval_list",
        &json!({"callerSessionId": admitted_session_id}),
    );
    let local_reply = http_post(
        LocalTarget::Loopback(&local_coordination),
        &approval_payload,
        &ProbeHeaders::default(),
    )?;
    let local_acceptance = require_local_admitted_acceptance(local_reply)?;

    let session_actor = json!({
        "endpoint": {"serviceId": service_id, "endpointId": "claude-local"},
        "sessionId": admitted_session_id,
    });
    let create_payload = tool_payload(
        "conversation_create",
        &json!({
            "operationId": "019f0000-0000-7000-8000-00000000a002",
            "endpoint": {"serviceId": service_id, "endpointId": "claude-local"},
            "createdBy": &session_actor,
            "approver": &session_actor,
            "workingDirectory": "/tmp",
            "access": "write-restricted",
            "mode": "plan",
        }),
    );
    let mut results = serde_json::Map::new();
    for (host_label, host_authority) in [("proxyHost", Some(authority)), ("loopbackHost", None)] {
        let approval_reply = http_post(
            LocalTarget::Loopback(&tailscale_coordination),
            &approval_payload,
            &ProbeHeaders {
                origin: None,
                host_authority: host_authority.clone(),
            },
        )?;
        let create_reply = http_post(
            LocalTarget::Loopback(tailscale),
            &create_payload,
            &ProbeHeaders {
                origin: None,
                host_authority,
            },
        )?;
        results.insert(
            host_label.to_owned(),
            json!({
                "approvalList": require_bearerless_refusal(approval_reply)?,
                "conversationCreate": require_bearerless_refusal(create_reply)?,
            }),
        );
    }
    Ok(json!({
        "sessionId": admitted_session_id,
        "localAcceptance": local_acceptance,
        "tailscaleProbes": Value::Object(results),
    }))
}
