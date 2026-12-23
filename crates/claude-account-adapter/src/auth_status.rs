//! Pure parsing of `claude auth status --json` (verified against claude 2.1.356).
use crate::ClaudeAdapterError as Error;
use serde::Deserialize;
use std::path::Path;
use switchboard_account_contracts::{AuthProbeResult, LocalPrincipalDigest, PrincipalSlotId};

/// The fields the Router reads. Unknown fields are ignored so a newer CLI keeps working,
/// but a known field with the wrong shape is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClaudeAuthStatus {
    pub logged_in: bool,
    pub auth_method: String,
    pub api_provider: String,
    pub email: Option<String>,
    pub org_id: Option<String>,
    pub subscription_type: Option<String>,
    pub login_expires_at_ms: Option<i64>,
    pub config_directory: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawAuthStatus {
    logged_in: bool,
    auth_method: String,
    api_provider: String,
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    org_id: Option<String>,
    #[serde(default)]
    subscription_type: Option<String>,
    #[serde(default)]
    login_expires_at: Option<serde_json::Value>,
    #[serde(default)]
    config_directory: Option<String>,
}

fn malformed(reason: &'static str) -> Error {
    Error::MalformedAuthStatus { reason }
}

fn text(value: String, reason: &'static str) -> Result<String, Error> {
    if value.trim().is_empty() || value.chars().any(char::is_control) {
        return Err(malformed(reason));
    }
    Ok(value)
}

fn optional_text(value: Option<String>, reason: &'static str) -> Result<Option<String>, Error> {
    value.map(|value| text(value, reason)).transpose()
}

/// `loginExpiresAt` is `null`, epoch milliseconds, or an RFC 3339 timestamp.
fn expiry(value: Option<serde_json::Value>) -> Result<Option<i64>, Error> {
    match value {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(serde_json::Value::Number(number)) => number
            .as_i64()
            .filter(|ms| *ms >= 0)
            .map(Some)
            .ok_or_else(|| malformed("loginExpiresAt is not epoch milliseconds")),
        Some(serde_json::Value::String(raw)) => chrono::DateTime::parse_from_rfc3339(&raw)
            .map(|at| Some(at.timestamp_millis()))
            .map_err(|_| malformed("loginExpiresAt is not RFC 3339")),
        Some(
            serde_json::Value::Bool(_) | serde_json::Value::Array(_) | serde_json::Value::Object(_),
        ) => Err(malformed("loginExpiresAt has an unexpected type")),
    }
}

pub fn parse_claude_auth_status_json(bytes: &[u8]) -> Result<ClaudeAuthStatus, Error> {
    let raw: RawAuthStatus =
        serde_json::from_slice(bytes).map_err(|_| malformed("not the auth status object"))?;
    let auth_method = text(raw.auth_method, "empty authMethod")?;
    if raw.logged_in == (auth_method == "none") {
        return Err(malformed("loggedIn contradicts authMethod"));
    }
    Ok(ClaudeAuthStatus {
        logged_in: raw.logged_in,
        auth_method,
        api_provider: text(raw.api_provider, "empty apiProvider")?,
        email: optional_text(raw.email, "invalid email")?,
        org_id: optional_text(raw.org_id, "invalid orgId")?,
        subscription_type: optional_text(raw.subscription_type, "invalid subscriptionType")?,
        login_expires_at_ms: expiry(raw.login_expires_at)?,
        config_directory: optional_text(raw.config_directory, "invalid configDirectory")?,
    })
}

impl ClaudeAuthStatus {
    /// The CLI must report the isolated directory it was given, when it reports one.
    pub fn check_config_directory(&self, expected: &Path) -> Result<(), Error> {
        match &self.config_directory {
            Some(observed) if Path::new(observed) != expected => {
                Err(Error::ConfigDirectoryMismatch)
            }
            Some(_) | None => Ok(()),
        }
    }

    /// A machine-local comparison key. A setup token reports no account, so its
    /// key names the method and provider only.
    fn local_digest(&self) -> Result<LocalPrincipalDigest, Error> {
        let key = match (&self.email, &self.org_id) {
            (Some(email), org) => format!(
                "claude:{}:{}",
                org.as_deref().unwrap_or("-"),
                email.to_lowercase()
            ),
            (None, Some(org)) => format!("claude-org:{org}"),
            (None, None) => format!("claude-{}:{}", self.auth_method, self.api_provider),
        };
        LocalPrincipalDigest::try_from(key).map_err(|_| malformed("invalid principal"))
    }
}

/// Map a parsed status onto the account vocabulary. `now_ms` comes from the injected clock.
pub fn map_auth_status(
    status: &ClaudeAuthStatus,
    expected: Option<&LocalPrincipalDigest>,
    slot: Option<PrincipalSlotId>,
    now_ms: i64,
) -> Result<AuthProbeResult, Error> {
    if !status.logged_in {
        return Ok(AuthProbeResult::SignedOut);
    }
    if status.login_expires_at_ms.is_some_and(|at| at <= now_ms) {
        return Ok(AuthProbeResult::ReauthRequired {
            reason: "Claude login expired".to_owned(),
        });
    }
    let observed = status.local_digest()?;
    if let Some(expected) = expected
        && *expected != observed
    {
        return Ok(AuthProbeResult::PrincipalMismatch {
            expected: expected.clone(),
            observed,
        });
    }
    let Some(principal_slot_id) = slot else {
        return Ok(AuthProbeResult::Unavailable);
    };
    Ok(AuthProbeResult::Authenticated {
        local_digest: observed,
        principal_slot_id,
        auth_mode: status.auth_method.clone(),
        plan_type: status.subscription_type.clone(),
    })
}

#[cfg(test)]
#[path = "auth_status_test.rs"]
mod tests;
