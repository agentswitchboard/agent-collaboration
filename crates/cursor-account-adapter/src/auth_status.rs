use serde::{Deserialize, Deserializer};
use switchboard_account_contracts::{
    AuthProbeResult as Auth, LocalPrincipalDigest, PrincipalSlotId,
};
use zeroize::Zeroizing;

fn principal_field<'de, D: Deserializer<'de>>(
    de: D,
) -> Result<Option<Zeroizing<String>>, D::Error> {
    Option::<String>::deserialize(de).map(|value| value.map(Zeroizing::new))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct Status {
    status: String,
    is_authenticated: Option<bool>,
    #[serde(default, deserialize_with = "principal_field")]
    account_id: Option<Zeroizing<String>>,
    #[serde(default, deserialize_with = "principal_field")]
    user_id: Option<Zeroizing<String>>,
    #[serde(default, deserialize_with = "principal_field")]
    email: Option<Zeroizing<String>>,
}
pub fn parse_cursor_status(bytes: &[u8], slot: PrincipalSlotId) -> Auth {
    parse_with_principal(bytes, |_, digest| authenticated(slot, digest))
}

pub(crate) fn authenticated(slot: PrincipalSlotId, local_digest: LocalPrincipalDigest) -> Auth {
    Auth::Authenticated {
        local_digest,
        principal_slot_id: slot,
        auth_mode: "cli".into(),
        plan_type: None,
    }
}

pub(crate) fn parse_with_principal(
    bytes: &[u8],
    on_authenticated: impl FnOnce(&str, LocalPrincipalDigest) -> Auth,
) -> Auth {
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
            let Some(subject) = status.account_id.or(status.user_id).or(status.email) else {
                return Auth::Unavailable;
            };
            let Ok(observed) = LocalPrincipalDigest::try_from(subject.as_str().to_owned()) else {
                return Auth::Unavailable;
            };
            on_authenticated(&subject, observed)
        }
        _ => Auth::Unavailable,
    }
}
