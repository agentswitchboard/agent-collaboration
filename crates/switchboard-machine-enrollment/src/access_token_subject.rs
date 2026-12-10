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

use serde::Deserialize;
use workspace_ids::PersonId;

use crate::SecretValue;

/// The URL-safe base64 alphabet a JWT segment is written in (RFC 4648 §5, RFC 7515 §2).
const BASE64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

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
    let decoded = decode_base64url(claims)?;
    let SubjectClaim { sub } = serde_json::from_slice(&decoded).ok()?;
    PersonId::try_from(sub).ok()
}

/// Decodes one unpadded base64url segment, or `None` when it is not one: a character outside
/// the alphabet, padding, a length no encoding has, or unused trailing bits that are not zero.
fn decode_base64url(segment: &str) -> Option<Vec<u8>> {
    if segment.len() % 4 == 1 {
        return None;
    }
    let mut decoded = Vec::with_capacity(segment.len() * 3 / 4);
    let mut buffer: u32 = 0;
    let mut bits: u32 = 0;
    for byte in segment.bytes() {
        let value = BASE64URL_ALPHABET
            .iter()
            .position(|&letter| letter == byte)?;
        buffer = (buffer << 6) | u32::try_from(value).ok()?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            decoded.push(u8::try_from((buffer >> bits) & 0xff).ok()?);
        }
    }
    // The bits left over must be the zero padding of the last character.
    (buffer & ((1 << bits) - 1) == 0).then_some(decoded)
}

/// Encodes `bytes` as unpadded base64url, for tests that build tokens.
#[cfg(test)]
pub(crate) fn encode_base64url_for_test(bytes: &[u8]) -> String {
    let mut encoded = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let mut group = [0_u8; 3];
        group[..chunk.len()].copy_from_slice(chunk);
        let value = (u32::from(group[0]) << 16) | (u32::from(group[1]) << 8) | u32::from(group[2]);
        for index in 0..=chunk.len() {
            let sextet = (value >> (18 - 6 * index)) & 0x3f;
            encoded.push(char::from(BASE64URL_ALPHABET[sextet as usize]));
        }
    }
    encoded
}

#[cfg(test)]
#[path = "access_token_subject_test.rs"]
mod tests;
