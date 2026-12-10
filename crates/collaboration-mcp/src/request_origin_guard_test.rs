//! The DNS-rebinding guard answers as the MCP library does, from the listener's own lists.

use axum::http::{HeaderMap, HeaderValue, StatusCode, Uri, header};

use super::*;

/// A loopback TCP listener on 127.0.0.1:4100, as the router configures it.
fn loopback() -> RequestOriginPolicy {
    RequestOriginPolicy::new(
        &["127.0.0.1".to_owned(), "localhost".to_owned()],
        &[
            "http://127.0.0.1:4100".to_owned(),
            "http://localhost:4100".to_owned(),
        ],
    )
}

/// The owner Unix socket: the library's default hosts, and no browser origin at all.
fn owner_socket() -> RequestOriginPolicy {
    RequestOriginPolicy::new(
        &[
            "localhost".to_owned(),
            "127.0.0.1".to_owned(),
            "::1".to_owned(),
        ],
        &[],
    )
}

fn headers(host: Option<&[u8]>, origin: Option<&[u8]>) -> HeaderMap {
    let mut map = HeaderMap::new();
    if let Some(host) = host {
        map.insert(header::HOST, HeaderValue::from_bytes(host).unwrap());
    }
    if let Some(origin) = origin {
        map.insert(header::ORIGIN, HeaderValue::from_bytes(origin).unwrap());
    }
    map
}

async fn answer(
    policy: &RequestOriginPolicy,
    host: Option<&[u8]>,
    origin: Option<&[u8]>,
) -> Option<(StatusCode, String)> {
    let response = policy.refusal(&Uri::from_static("/mcp/session"), &headers(host, origin))?;
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), 1024)
        .await
        .unwrap();
    Some((status, String::from_utf8(body.to_vec()).unwrap()))
}

#[tokio::test]
async fn the_listeners_own_hosts_and_origins_pass() {
    let policy = loopback();
    for (host, origin) in [
        (&b"127.0.0.1:4100"[..], None),
        (b"localhost:4100", None),
        (b"LOCALHOST:4100", Some(&b"http://localhost:4100"[..])),
        (b"127.0.0.1:4100", Some(b"http://127.0.0.1:4100")),
    ] {
        assert_eq!(answer(&policy, Some(host), origin).await, None, "{host:?}");
    }
    assert_eq!(answer(&owner_socket(), Some(b"[::1]"), None).await, None);
}

#[tokio::test]
async fn a_foreign_or_unreadable_host_is_refused_like_the_library() {
    let policy = loopback();
    let forbidden = Some((
        StatusCode::FORBIDDEN,
        "Forbidden: Host header is not allowed".to_owned(),
    ));
    assert_eq!(
        answer(&policy, Some(b"rebound.example:4100"), None).await,
        forbidden
    );
    assert_eq!(
        answer(&policy, Some(b"bad host"), None).await,
        Some((
            StatusCode::BAD_REQUEST,
            "Bad Request: Invalid Host header".to_owned()
        ))
    );
    assert_eq!(
        answer(&policy, Some(b"\xff"), None).await,
        Some((
            StatusCode::BAD_REQUEST,
            "Bad Request: Invalid Host header encoding".to_owned()
        ))
    );
    assert_eq!(
        answer(&policy, None, None).await,
        Some((
            StatusCode::BAD_REQUEST,
            "Bad Request: missing Host header".to_owned()
        ))
    );
}

#[tokio::test]
async fn a_foreign_or_unreadable_origin_is_refused_like_the_library() {
    let policy = loopback();
    let not_allowed = Some((
        StatusCode::FORBIDDEN,
        "Forbidden: Origin header is not allowed".to_owned(),
    ));
    for origin in [
        &b"http://localhost:4101"[..],
        b"https://localhost:4100",
        b"http://rebound.example:4100",
        b"null",
    ] {
        assert_eq!(
            answer(&policy, Some(b"localhost:4100"), Some(origin)).await,
            not_allowed,
            "{origin:?}"
        );
    }
    assert_eq!(
        answer(&policy, Some(b"localhost:4100"), Some(b"not a uri")).await,
        Some((
            StatusCode::FORBIDDEN,
            "Forbidden: Invalid Origin header".to_owned()
        ))
    );
    assert_eq!(
        answer(
            &owner_socket(),
            Some(b"localhost"),
            Some(b"http://localhost")
        )
        .await,
        not_allowed,
        "the owner socket accepts no browser origin"
    );
}
