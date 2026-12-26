//! The HTTPS client both ports share. The process's TLS provider is the one
//! `switchboard-outbound-tls` installed.

use std::time::Duration;

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// An approval can keep a connection silent for a long time; a dead one has to be noticed.
const KEEPALIVE: Duration = Duration::from_secs(30);

#[derive(Clone, Copy, Debug, Eq, PartialEq, thiserror::Error)]
#[error("the connector HTTPS client could not be configured")]
pub struct OutboundClientError;

/// A credential goes to the address it was meant for and nowhere else: no redirect, no proxy.
/// Each request has a connection of its own and is never repeated by the library, so a failure
/// to connect is a request that was not sent, and closing one closes it at the other end.
fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .https_only(true)
        .http1_only()
        .pool_max_idle_per_host(0)
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .no_proxy()
        .connect_timeout(CONNECT_TIMEOUT)
        .tcp_keepalive(KEEPALIVE)
}

pub(crate) fn client() -> Result<reqwest::Client, OutboundClientError> {
    builder().build().map_err(|_| OutboundClientError)
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn client_trusting(
    certificate_pem: &[u8],
) -> Result<reqwest::Client, OutboundClientError> {
    let certificate =
        reqwest::Certificate::from_pem(certificate_pem).map_err(|_| OutboundClientError)?;
    builder()
        .add_root_certificate(certificate)
        .build()
        .map_err(|_| OutboundClientError)
}

/// `Authorization` for `token`, marked so the library never prints it.
pub(crate) fn bearer(token: &crate::TokenText) -> Option<reqwest::header::HeaderValue> {
    let text = zeroize::Zeroizing::new(format!("Bearer {}", token.expose()));
    let mut value = reqwest::header::HeaderValue::from_str(&text).ok()?;
    value.set_sensitive(true);
    Some(value)
}

/// `Retry-After` in seconds, or as a date read against the answer's own `Date`.
pub(crate) fn retry_after(headers: &reqwest::header::HeaderMap) -> Option<Duration> {
    let value = headers.get(reqwest::header::RETRY_AFTER)?.to_str().ok()?;
    if let Ok(seconds) = value.trim().parse() {
        return Some(Duration::from_secs(seconds));
    }
    let named = httpdate::parse_http_date(value).ok()?;
    Some(
        named
            .duration_since(answered_at(headers)?)
            .unwrap_or_default(),
    )
}

pub(crate) fn answered_at(headers: &reqwest::header::HeaderMap) -> Option<std::time::SystemTime> {
    let value = headers.get(reqwest::header::DATE)?.to_str().ok()?;
    httpdate::parse_http_date(value).ok()
}
