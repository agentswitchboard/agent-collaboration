//! Pure parsing of `agy login --status` (verified against agy 1.6.3).
use crate::AntigravityAdapterError as Error;
use switchboard_account_contracts::{
    AccountProfile, AuthProbeResult, HarnessAuthMethod, LocalPrincipalDigest,
};

const NOT_SIGNED_IN: [&str; 3] = [
    "Error: not signed in; run 'agy login' to sign in",
    "Error: not signed in",
    "not signed in",
];
const OAUTH_AUTH_MODE: &str = "google-oauth";

fn invalid(reason: &'static str) -> Error {
    Error::InvalidProbeOutput { reason }
}

/// `agy` 1.6.3 reports `Error: not signed in; run 'agy login' to sign in` on stderr.
/// Version 1.6.4 can include one parenthesized reason. A Google OAuth login
/// yields its principal, and all other output fails closed.
pub fn parse_agy_login_status(text: &str) -> Result<Option<String>, Error> {
    let line = text.trim();
    let explained = line
        .strip_prefix("Error: not signed in (")
        .and_then(|tail| tail.strip_suffix("); run 'agy login' to sign in"))
        .is_some_and(|reason| {
            !reason.trim().is_empty()
                && !reason.contains(['(', ')', '[', ']'])
                && !reason.chars().any(char::is_control)
        });
    if NOT_SIGNED_IN.contains(&line) || explained {
        return Ok(None);
    }
    let line = line.strip_suffix('.').unwrap_or(line);
    line.strip_prefix("Signed in as ")
        .and_then(|rest| rest.strip_suffix(" (Google OAuth)"))
        .filter(|id| !id.is_empty() && !id.chars().any(|c| c.is_whitespace() || c.is_control()))
        .map(|id| Some(id.to_owned()))
        .ok_or_else(|| invalid("not a recognised login status line"))
}

fn digest(key: String) -> Result<LocalPrincipalDigest, Error> {
    LocalPrincipalDigest::try_from(key).map_err(|_| invalid("invalid principal"))
}

/// Compare against the profile store's enrolled principal. API-key rotation
/// retains the same local profile identity without deriving an ID from key bytes.
pub fn map_agy_auth_status(
    signed_in_as: Option<&str>,
    profile: &AccountProfile,
) -> Result<AuthProbeResult, Error> {
    let (observed, auth_mode) = match (profile.auth_method, signed_in_as) {
        (HarnessAuthMethod::OAuth, Some(id)) => (
            digest(format!("antigravity:{}", id.to_lowercase()))?,
            OAUTH_AUTH_MODE,
        ),
        (HarnessAuthMethod::OAuth, None) => return Ok(AuthProbeResult::SignedOut),
        (HarnessAuthMethod::ApiKey, None) => (
            digest(format!(
                "antigravity-gemini-api-key:{}",
                String::from(profile.profile_id)
            ))?,
            crate::GEMINI_API_KEY_KIND,
        ),
        (HarnessAuthMethod::ApiKey, Some(_)) | (HarnessAuthMethod::SetupToken, _) => {
            return Err(Error::AuthMethodMismatch);
        }
    };
    if let Some(expected) = &profile.local_principal_digest
        && *expected != observed
    {
        return Ok(AuthProbeResult::PrincipalMismatch {
            expected: expected.clone(),
            observed,
        });
    }
    let Some(principal_slot_id) = profile.principal_slot_id else {
        return Ok(AuthProbeResult::Unavailable);
    };
    Ok(AuthProbeResult::Authenticated {
        local_digest: observed,
        principal_slot_id,
        auth_mode: auth_mode.to_owned(),
        plan_type: None,
    })
}

#[cfg(test)]
#[path = "auth_status_test.rs"]
mod tests;
