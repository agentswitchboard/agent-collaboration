//! The enrolling person named by a granted access token (`initiative/D135`, `mac-cutover/G1`).
//!
//! Sign-in's machine access token is a signed JWT whose `sub` is the enrolling person's
//! UUIDv7 `PersonId`; the Mac receives it directly from sign-in over TLS on enrollment and on
//! every refresh rotation. The Mac reads `sub` only to record who enrolled it, so the local
//! owner proof can name that person; nothing is authorized by this claim alone, and the token's
//! signature is not checked here.
//!
//! A token that is not a JWT, carries no `sub`, or whose `sub` is not a canonical UUIDv7 names
//! no one: the grant still enrolls the machine, and local owner proofs stay refused until a
//! grant names the person.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;
use workspace_ids::PersonId;

use crate::SecretValue;

/// The one claim the Mac reads; every other claim is ignored.
#[derive(Deserialize)]
struct SubjectClaim {
    sub: String,
}

/// The enrolling person `access_token` names, or `None` when it names no one.
pub(crate) fn enrolling_person(access_token: &SecretValue) -> Option<PersonId> {
    let mut segments = access_token.expose_secret().split('.');
    let (Some(_header), Some(claims), Some(_signature), None) = (
        segments.next(),
        segments.next(),
        segments.next(),
        segments.next(),
    ) else {
        return None;
    };
    let decoded = URL_SAFE_NO_PAD.decode(claims).ok()?;
    let SubjectClaim { sub } = serde_json::from_slice(&decoded).ok()?;
    PersonId::try_from(sub).ok()
}

#[cfg(test)]
#[path = "access_token_subject_test.rs"]
mod tests;
