//! Decode Sign-in responses without passing response text or polling secrets to the CLI.
use std::{
    fmt,
    time::{Duration, SystemTime},
};

use reqwest::StatusCode;
use serde::Deserialize;
use url::Url;
use zeroize::Zeroizing;

use crate::{
    FleetLoginError, FleetTarget,
    device_login_machine::{DevicePollOutcome as Poll, MAX_START_INTERVAL},
    sign_in_body::MAX_RESPONSE_BYTES,
};

pub struct DeviceLoginInstructions {
    pub user_code: String,
    pub verification_uri: Url,
}

pub(crate) struct DeviceCodeSecret(Zeroizing<String>);

impl fmt::Debug for DeviceCodeSecret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("DeviceCodeSecret([redacted])")
    }
}

impl DeviceCodeSecret {
    fn new(value: Zeroizing<String>) -> Result<Self, FleetLoginError> {
        if value.is_empty() || value.len() > 2048 || !value.bytes().all(|b| b.is_ascii_graphic()) {
            return Err(FleetLoginError::InvalidDeviceResponse);
        }
        Ok(Self(value))
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

pub(crate) struct DeviceAuthorization {
    pub(crate) device_code: DeviceCodeSecret,
    pub(crate) instructions: DeviceLoginInstructions,
    pub(crate) expires_in: Duration,
    pub(crate) interval: Duration,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StartReply {
    device_code: Zeroizing<String>,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    interval: u64,
}

pub(crate) fn decode_device_authorization(
    body: &[u8],
    target: &FleetTarget,
) -> Result<DeviceAuthorization, FleetLoginError> {
    let invalid = FleetLoginError::InvalidDeviceResponse;
    if body.len() > MAX_RESPONSE_BYTES {
        return Err(invalid);
    }
    let reply: StartReply = serde_json::from_slice(body).map_err(|_| invalid)?;
    let device_code = DeviceCodeSecret::new(reply.device_code)?;
    let user_code = reply.user_code;
    let verification_uri = Url::parse(&reply.verification_uri).map_err(|_| invalid)?;
    let interval = Duration::from_secs(reply.interval);
    if user_code.is_empty()
        || user_code.len() > 64
        || !user_code.bytes().all(|b| b.is_ascii_graphic())
        || user_code.contains(device_code.expose())
        || verification_uri.scheme() != "https"
        || verification_uri.origin() != target.issuer_origin()
        || verification_uri.path() != "/device"
        || !verification_uri.username().is_empty()
        || verification_uri.password().is_some()
        || verification_uri.query().is_some()
        || verification_uri.fragment().is_some()
        || reply.expires_in == 0
        || interval.is_zero()
        || interval > MAX_START_INTERVAL
    {
        return Err(invalid);
    }
    Ok(DeviceAuthorization {
        device_code,
        instructions: DeviceLoginInstructions {
            user_code,
            verification_uri,
        },
        expires_in: Duration::from_secs(reply.expires_in),
        interval,
    })
}

#[derive(Deserialize)]
struct OAuthError {
    error: Zeroizing<String>,
}

pub(crate) fn decode_poll_error(body: &[u8]) -> Poll {
    let invalid = Poll::Refused("invalid response");
    if body.len() > MAX_RESPONSE_BYTES {
        return invalid;
    }
    let Ok(reply) = serde_json::from_slice::<OAuthError>(body) else {
        return invalid;
    };
    match reply.error.as_str() {
        "authorization_pending" => Poll::Pending,
        "slow_down" => Poll::SlowDown,
        "access_denied" => Poll::Denied,
        "expired_token" => Poll::Expired,
        word => {
            // Only protocol words can reach a terminal. A server can reflect secrets in any field.
            const REASONS: &[&str] = &[
                "invalid_grant",
                "invalid_client",
                "invalid_request",
                "invalid_dpop_proof",
                "invalid_scope",
                "unauthorized_client",
                "unsupported_grant_type",
                "invalid_target",
                "server_error",
                "temporarily_unavailable",
                "use_dpop_nonce",
            ];
            Poll::Refused(
                REASONS
                    .iter()
                    .copied()
                    .find(|reason| *reason == word)
                    .unwrap_or("unknown error"),
            )
        }
    }
}

pub(crate) fn sign_in_unavailable(status: StatusCode) -> bool {
    matches!(status.as_u16(), 408 | 429 | 500..=599)
}

/// For statuses other than 200 and 400, never read the body.
pub(crate) fn classify_status(
    status: StatusCode,
    retry_after: Option<&str>,
    now: SystemTime,
) -> Poll {
    if sign_in_unavailable(status) {
        Poll::Unavailable {
            retry_after: retry_after.and_then(|value| retry_delay(value, now)),
        }
    } else {
        Poll::Refused(
            status
                .canonical_reason()
                .unwrap_or("unexpected HTTP status"),
        )
    }
}

fn retry_delay(value: &str, now: SystemTime) -> Option<Duration> {
    if let Ok(seconds) = value.parse::<u64>() {
        return Some(Duration::from_secs(seconds));
    }
    Some(
        httpdate::parse_http_date(value)
            .ok()?
            .duration_since(now)
            .unwrap_or_default(),
    )
}

#[cfg(test)]
#[path = "device_login_answers_test.rs"]
mod tests;
