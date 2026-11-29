//! Reads one native upgrade request into central's shared link checks.
use axum::http::{
    HeaderMap, HeaderName, Method, StatusCode, Uri,
    header::{AUTHORIZATION, ORIGIN, SEC_WEBSOCKET_PROTOCOL, UPGRADE},
};
use collaboration_central_core::central_link_gate::{
    CentralLinkRoute, LinkUpgradeRequest, check_link_upgrade,
};

const DPOP: HeaderName = HeaderName::from_static("dpop");

/// Every value of `name`; a value that is not text still counts as present
/// and matches nothing.
fn values<'a>(headers: &'a HeaderMap, name: &HeaderName) -> Vec<&'a str> {
    headers
        .get_all(name)
        .iter()
        .map(|value| value.to_str().unwrap_or("\0"))
        .collect()
}

/// The bearer to verify, or the empty refusal status for this route.
pub(super) fn gate_upgrade(
    route: CentralLinkRoute,
    method: &Method,
    uri: &Uri,
    headers: &HeaderMap,
    allowed_web_origin: &str,
) -> Result<String, StatusCode> {
    let upgrade = values(headers, &UPGRADE);
    let origin = values(headers, &ORIGIN);
    let authorization = values(headers, &AUTHORIZATION);
    let dpop = values(headers, &DPOP);
    let subprotocol = values(headers, &SEC_WEBSOCKET_PROTOCOL);
    check_link_upgrade(
        route,
        &LinkUpgradeRequest {
            method_is_get: method == Method::GET,
            query: uri.query(),
            upgrade: &upgrade,
            origin: &origin,
            authorization: &authorization,
            dpop: &dpop,
            subprotocol: &subprotocol,
        },
        allowed_web_origin,
    )
    .map(str::to_owned)
    .map_err(|refusal| {
        StatusCode::from_u16(refusal.status(route)).unwrap_or(StatusCode::UNAUTHORIZED)
    })
}
