//! Pure parsing of `agy login --status` (verified against agy 1.6.3).
use crate::AntigravityAdapterError as Error;
use switchboard_account_contracts::{
    AccountProfileId, AuthProbeResult, LocalPrincipalDigest, PrincipalSlotId,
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
/// Only that line and the two short forms mean signed out. A Google OAuth login
/// yields its principal, and all other output fails closed.
pub fn parse_agy_login_status(text: &str) -> Result<Option<String>, Error> {
    let line = text.trim();
    if NOT_SIGNED_IN.contains(&line) {
        return Ok(None);
    }
    let line = line.strip_suffix('.').unwrap_or(line);
    line.strip_prefix("Signed in as ")
        .and_then(|rest| rest.strip_suffix(" (Google OAuth)"))
        .filter(|id| !id.is_empty() && !id.chars().any(|c| c.is_whitespace() || c.is_control()))
        .map(|id| Some(id.to_owned()))
        .ok_or_else(|| invalid("not a recognised login status line"))
}

pub(crate) fn oauth_principal(id: &str) -> zeroize::Zeroizing<String> {
    zeroize::Zeroizing::new(format!("antigravity:{}", id.to_lowercase()))
}

fn digest(key: String) -> Result<LocalPrincipalDigest, Error> {
    LocalPrincipalDigest::try_from(key).map_err(|_| invalid("invalid principal"))
}

/// Map a probed login onto the account vocabulary. A profile that is not signed in
/// through OAuth but holds its own credential (a sealed personal Gemini API key or an
/// active commercial lease, named by `profile_credential_mode`) authenticates by it;
/// its machine-local key names the profile and the mode, never the secret.
pub fn map_agy_auth_status(
    signed_in_as: Option<&str>,
    profile_credential_mode: Option<&str>,
    profile_id: AccountProfileId,
    expected: Option<&LocalPrincipalDigest>,
    slot: Option<PrincipalSlotId>,
) -> Result<AuthProbeResult, Error> {
    let (observed, auth_mode) = match (signed_in_as, profile_credential_mode) {
        (Some(id), _) => (digest(oauth_principal(id).to_string())?, OAUTH_AUTH_MODE),
        (None, Some(mode)) => (
            digest(format!("antigravity-{mode}:{}", String::from(profile_id)))?,
            mode,
        ),
        (None, None) => return Ok(AuthProbeResult::SignedOut),
    };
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
        auth_mode: auth_mode.to_owned(),
        plan_type: None,
    })
}

#[cfg(test)]
#[path = "auth_status_test.rs"]
mod tests;
