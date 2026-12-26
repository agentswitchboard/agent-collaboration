//! The Worker front door for central's WebSocket routes: `/ws/web`, `/ws/cli`
//! and the machine `/link`. Before any Durable Object is addressed it runs
//! central's shared request checks and verifies the bearer's signature,
//! expiry, audience and organization against sign-in's keys. Only a request
//! that passes reaches the organization's object, rebuilt from an allowlist
//! of headers; the object checks everything again.
use crate::object_location::ObjectAddress;
use crate::sign_in_trust::{
    ALLOWED_WEB_ORIGIN_VARIABLE, CloudflareSignInTrust, CloudflareSignInTrustLoad,
};
use central_link_protocol::{MAC_VOCABULARY_HEADER, MacVocabulary};
use collaboration_central_core::central_link_gate::{
    CentralLinkRoute, LinkGateRefusal, LinkUpgradeRequest, check_link_upgrade,
};
use fleet_identity_protocol::OrganizationId;
use fleet_signin::IssuerKeyCache;
use std::sync::Arc;
use worker::{Env, Headers, Method, Request, RequestInit, Response, Result};

pub(crate) use crate::central_entry_header::{
    CENTRAL_ENTRY_HEADER as ENTRY_HEADER, empty_response as empty,
};
/// A WebSocket upgrade that passed the front door.
pub(crate) const PUBLIC_WS_ENTRY: &str = "public-ws";

/// The headers a link upgrade carries to its object; all others are dropped.
const FORWARDED_HEADERS: [&str; 6] = [
    "upgrade",
    "connection",
    "sec-websocket-key",
    "sec-websocket-version",
    "sec-websocket-extensions",
    "sec-websocket-protocol",
];

pub(crate) fn link_route(
    path: &str,
) -> Option<(CentralLinkRoute, std::result::Result<OrganizationId, ()>)> {
    let (route, organization) = CentralLinkRoute::from_path(path)?;
    Some((
        route,
        OrganizationId::try_from(organization.to_owned()).map_err(|_| ()),
    ))
}

thread_local! {
    /// The front door's issuer keys, shared by every request this isolate
    /// serves, so unauthenticated traffic cannot make each request fetch them.
    static FRONT_DOOR_KEYS: Arc<IssuerKeyCache> = Arc::default();
}

/// A header as the Worker presents it: every value combined into one.
fn values(request: &Request, name: &str) -> Result<Vec<String>> {
    Ok(request.headers().get(name)?.into_iter().collect())
}

pub(crate) fn mac_vocabulary(request: &Request) -> Result<MacVocabulary> {
    let header = values(request, MAC_VOCABULARY_HEADER)?;
    let borrowed = borrow(&header);
    Ok(MacVocabulary::from_header_values(&borrowed))
}

fn borrow(values: &[String]) -> Vec<&str> {
    values.iter().map(String::as_str).collect()
}

/// The bearer, once the request has the route's shape; otherwise its status.
pub(crate) fn gate(
    route: CentralLinkRoute,
    request: &Request,
    allowed_web_origin: &str,
) -> Result<std::result::Result<String, u16>> {
    let url = request.url()?;
    let upgrade = values(request, "upgrade")?;
    let origin = values(request, "origin")?;
    let authorization = values(request, "authorization")?;
    let dpop = values(request, "dpop")?;
    let subprotocol = values(request, "sec-websocket-protocol")?;
    let (upgrade, origin, authorization, dpop, subprotocol) = (
        borrow(&upgrade),
        borrow(&origin),
        borrow(&authorization),
        borrow(&dpop),
        borrow(&subprotocol),
    );
    Ok(check_link_upgrade(
        route,
        &LinkUpgradeRequest {
            method_is_get: request.method() == Method::Get,
            query: url.query(),
            upgrade: &upgrade,
            origin: &origin,
            authorization: &authorization,
            dpop: &dpop,
            subprotocol: &subprotocol,
        },
        allowed_web_origin,
    )
    .map(str::to_owned)
    .map_err(|refusal: LinkGateRefusal| refusal.status(route)))
}

/// The configured list of 1..=4 comma-separated canonical web origins,
/// or empty (which admits nobody) when absent. The shared gate validates it.
pub(crate) fn allowed_web_origin(env: &Env) -> String {
    env.var(ALLOWED_WEB_ORIGIN_VARIABLE)
        .map(|value| value.to_string())
        .unwrap_or_default()
}

pub(crate) async fn forward(
    request: Request,
    env: &Env,
    route: CentralLinkRoute,
    organization: std::result::Result<OrganizationId, ()>,
) -> Result<Response> {
    // Order: request shape (400, 405/426), then trust (503), then Origin (403)
    // and credential carriage (401), then the bearer itself (401).
    let checked = gate(route, &request, &allowed_web_origin(env))?;
    if let Err(status @ (400 | 405 | 426)) = checked {
        return empty(status);
    }
    let Ok(organization) = organization else {
        return empty(400);
    };
    // Production verifies on the platform clock; fixtures on the held one.
    #[cfg(not(feature = "test-support"))]
    let clock: Arc<dyn fleet_runtime_ports::Clock> = Arc::new(crate::worker_clock::CloudflareClock);
    #[cfg(feature = "test-support")]
    let clock = front_door_probe::clock(env, &organization).await?;
    let cache = FRONT_DOOR_KEYS.with(Arc::clone);
    let verification = match CloudflareSignInTrust::from_env_with_cache(
        env,
        organization.clone(),
        clock.clone(),
        cache,
    ) {
        CloudflareSignInTrustLoad::Ready(verification) => verification,
        // C2, fail closed: without usable trust no object is woken on any route.
        CloudflareSignInTrustLoad::NotConfigured
        | CloudflareSignInTrustLoad::ConfiguredButUnavailable(_) => return empty(503),
    };
    let token = match checked {
        Ok(token) => token,
        Err(status) => return empty(status),
    };
    let verified_expires_at_ms = match verification
        .verify_public_link(route, &token, &organization)
        .await
    {
        Ok(deadline) => deadline,
        Err(status) => return empty(status.as_u16()),
    };
    let address = ObjectAddress::Central(organization);
    let forwarded = rebuild(&request, route, &address)?;
    if clock.now().unix_millis() >= verified_expires_at_ms {
        return empty(401);
    }
    crate::object_stub::stub(env, &address)?
        .fetch_with_request(forwarded)
        .await
}

/// A fresh request carrying only what the object needs to re-run the checks.
fn rebuild(request: &Request, route: CentralLinkRoute, address: &ObjectAddress) -> Result<Request> {
    let headers = Headers::new();
    for name in FORWARDED_HEADERS {
        if let Some(value) = request.headers().get(name)? {
            headers.set(name, &value)?;
        }
    }
    let extra: &[&str] = match route {
        CentralLinkRoute::Web => &["origin"],
        CentralLinkRoute::Machine => &["authorization", MAC_VOCABULARY_HEADER],
        CentralLinkRoute::Cli => &[],
    };
    for name in extra {
        if let Some(value) = request.headers().get(name)? {
            headers.set(name, &value)?;
        }
    }
    crate::cloudflare_transport::address_header(&headers, address)?;
    headers.set(ENTRY_HEADER, PUBLIC_WS_ENTRY)?;
    let mut init = RequestInit::new();
    init.with_method(Method::Get).with_headers(headers);
    Request::new_with_init(
        &format!("https://central.internal{}", request.path()),
        &init,
    )
}

#[cfg(feature = "test-support")]
#[path = "workspace_link_entry_probe.rs"]
pub(crate) mod front_door_probe;
