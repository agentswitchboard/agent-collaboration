use switchboard_account_contracts::{
    AuthProbeResult as Auth, LocalPrincipalDigest, PrincipalSlotId,
};
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    status: String,
    is_authenticated: Option<bool>,
    account_id: Option<String>,
    user_id: Option<String>,
    email: Option<String>,
}
pub fn parse_cursor_status(bytes: &[u8], slot: PrincipalSlotId) -> Auth {
    let Ok(status) = serde_json::from_slice::<Status>(bytes) else {
        return Auth::Unavailable;
    };
    match (status.status.as_str(), status.is_authenticated) {
        ("unauthenticated" | "signed_out", Some(false)) => Auth::SignedOut,
        ("expired" | "reauth_required" | "reauthRequired", None | Some(false)) => {
            Auth::ReauthRequired {
                reason: "login required".into(),
            }
        }
        ("authenticated", Some(true)) => {
            let Some(local_digest) = status
                .account_id
                .or(status.user_id)
                .or(status.email)
                .and_then(|s| LocalPrincipalDigest::try_from(s).ok())
            else {
                return Auth::Unavailable;
            };
            Auth::Authenticated {
                local_digest,
                principal_slot_id: slot,
                auth_mode: "cli".into(),
                plan_type: None,
            }
        }
        _ => Auth::Unavailable,
    }
}
