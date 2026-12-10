//! The listener's DNS-rebinding check, before anything else answers a request
//! (`mac-cutover/DEL-15`, Lead decision G7).
//!
//! The session read tools are answered by this crate's own handler, in front of the MCP
//! library, so the library's Host and Origin checks no longer stand between a browser and
//! every answer. This layer applies the same checks to every request, from the same allowed
//! hosts and origins the listener gives the library, with the same answers: a Host that is not
//! allowed is `403`, a missing, malformed or non-UTF-8 Host is `400`, and a present Origin that
//! is malformed or not allowed is `403`. Origin validation is always enforced here, as every
//! listener enforces it; a request without an Origin passes, as it does in the library. The
//! library keeps its own checks behind this one.

use axum::{
    body::Body,
    extract::{Request, State},
    http::{HeaderMap, StatusCode, Uri, header},
    middleware::Next,
    response::{IntoResponse, Response},
};

/// The hosts and origins one listener accepts.
#[derive(Clone, Debug)]
pub(crate) struct RequestOriginPolicy {
    allowed_hosts: Vec<Authority>,
    allowed_origins: Vec<AllowedOrigin>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct Authority {
    host: String,
    port: Option<u16>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum Origin {
    Null,
    Tuple {
        scheme: String,
        host: String,
        port: Option<u16>,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AllowedPort {
    Any,
    Unspecified,
    Exact(u16),
}

#[derive(Clone, Debug, Eq, PartialEq)]
enum AllowedOrigin {
    Null,
    Tuple {
        scheme: String,
        host: String,
        port: AllowedPort,
    },
}

fn normalize_host(host: &str) -> String {
    host.trim_matches('[')
        .trim_matches(']')
        .to_ascii_lowercase()
}

fn authority(host: &str, port: Option<u16>) -> Authority {
    Authority {
        host: normalize_host(host),
        port,
    }
}

fn parse_allowed_host(allowed: &str) -> Option<Authority> {
    let allowed = allowed.trim();
    if allowed.is_empty() {
        return None;
    }
    Some(match axum::http::uri::Authority::try_from(allowed) {
        Ok(parsed) => authority(parsed.host(), parsed.port_u16()),
        Err(_) => authority(allowed, None),
    })
}

fn parse_origin(value: &str) -> Option<Origin> {
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    if value.eq_ignore_ascii_case("null") {
        return Some(Origin::Null);
    }
    let uri = Uri::try_from(value).ok()?;
    let scheme = uri.scheme_str()?.to_ascii_lowercase();
    let parsed = uri.authority()?;
    Some(Origin::Tuple {
        scheme,
        host: normalize_host(parsed.host()),
        port: parsed.port_u16(),
    })
}

fn parse_allowed_origin(value: &str) -> Option<AllowedOrigin> {
    let value = value.trim();
    if let Some(base) = value.strip_suffix(":*") {
        let Origin::Tuple {
            scheme,
            host,
            port: None,
        } = parse_origin(base)?
        else {
            return None;
        };
        return Some(AllowedOrigin::Tuple {
            scheme,
            host,
            port: AllowedPort::Any,
        });
    }
    Some(match parse_origin(value)? {
        Origin::Null => AllowedOrigin::Null,
        Origin::Tuple { scheme, host, port } => AllowedOrigin::Tuple {
            scheme,
            host,
            port: port.map_or(AllowedPort::Unspecified, AllowedPort::Exact),
        },
    })
}

fn default_port(scheme: &str) -> Option<u16> {
    match scheme {
        "http" => Some(80),
        "https" => Some(443),
        _ => None,
    }
}

impl AllowedPort {
    fn matches(self, scheme: &str, port: Option<u16>) -> bool {
        match self {
            Self::Any | Self::Unspecified => true,
            Self::Exact(allowed) => port.or_else(|| default_port(scheme)) == Some(allowed),
        }
    }
}

impl RequestOriginPolicy {
    /// The policy for the hosts and origins the listener gives the MCP library.
    pub(crate) fn new(allowed_hosts: &[String], allowed_origins: &[String]) -> Self {
        Self {
            allowed_hosts: allowed_hosts
                .iter()
                .filter_map(|host| parse_allowed_host(host))
                .collect(),
            allowed_origins: allowed_origins
                .iter()
                .filter_map(|origin| parse_allowed_origin(origin))
                .collect(),
        }
    }

    fn host_is_allowed(&self, host: &Authority) -> bool {
        self.allowed_hosts.is_empty()
            || self.allowed_hosts.iter().any(|allowed| {
                allowed.host == host.host && allowed.port.is_none_or(|port| host.port == Some(port))
            })
    }

    fn origin_is_allowed(&self, origin: &Origin) -> bool {
        self.allowed_origins
            .iter()
            .any(|allowed| match (allowed, origin) {
                (AllowedOrigin::Null, Origin::Null) => true,
                (
                    AllowedOrigin::Tuple {
                        scheme: allowed_scheme,
                        host: allowed_host,
                        port: allowed_port,
                    },
                    Origin::Tuple { scheme, host, port },
                ) => {
                    allowed_scheme == scheme
                        && allowed_host == host
                        && allowed_port.matches(scheme, *port)
                }
                _ => false,
            })
    }

    /// The refusal for a request this listener must not answer, or `None` to go on.
    pub(crate) fn refusal(&self, uri: &Uri, headers: &HeaderMap) -> Option<Response> {
        let host = match headers.get(header::HOST) {
            Some(value) => {
                let Ok(text) = value.to_str() else {
                    return Some(bad_request("Bad Request: Invalid Host header encoding"));
                };
                let Ok(parsed) = axum::http::uri::Authority::try_from(text) else {
                    return Some(bad_request("Bad Request: Invalid Host header"));
                };
                authority(parsed.host(), parsed.port_u16())
            }
            None => match uri.authority() {
                Some(parsed) => authority(parsed.host(), parsed.port_u16()),
                None => return Some(bad_request("Bad Request: missing Host header")),
            },
        };
        if !self.host_is_allowed(&host) {
            return Some(forbidden("Forbidden: Host header is not allowed"));
        }
        let origin = headers.get(header::ORIGIN)?;
        let Ok(text) = origin.to_str() else {
            return Some(forbidden("Forbidden: Invalid Origin header encoding"));
        };
        let Some(origin) = parse_origin(text) else {
            return Some(forbidden("Forbidden: Invalid Origin header"));
        };
        (!self.origin_is_allowed(&origin))
            .then(|| forbidden("Forbidden: Origin header is not allowed"))
    }
}

fn forbidden(message: &'static str) -> Response {
    (StatusCode::FORBIDDEN, Body::from(message)).into_response()
}

fn bad_request(message: &'static str) -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(header::CONTENT_TYPE, "text/plain; charset=utf-8")],
        message,
    )
        .into_response()
}

/// Refuses a request from a host or origin the listener does not serve, before any handler.
pub(crate) async fn guard_request_origin(
    State(policy): State<RequestOriginPolicy>,
    request: Request,
    next: Next,
) -> Response {
    match policy.refusal(request.uri(), request.headers()) {
        Some(refusal) => refusal,
        None => next.run(request).await,
    }
}

#[cfg(test)]
#[path = "request_origin_guard_test.rs"]
mod tests;
