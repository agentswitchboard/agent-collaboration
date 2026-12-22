//! The digest a request id is bound to (R60): the session, the action with its content, target
//! and settings, the display alias and the sender's order. A repeat must match it exactly.

use sha2::{Digest, Sha512};
use switchboard_session_calls::{BeginStageRequest, CommandRequest};
use switchboard_session_payloads::Sha512Hex;

/// The lower-case hex SHA-512 of `bytes`.
#[must_use]
pub fn sha512_hex(bytes: &[u8]) -> Sha512Hex {
    let digest = Sha512::digest(bytes);
    let text = format!("{digest:x}");
    // 64 bytes always print as 128 lower-case hex digits.
    text.parse().unwrap_or_else(|_| unreachable_digest())
}

#[expect(
    clippy::panic,
    reason = "a SHA-512 always prints as 128 lower-case hex digits"
)]
fn unreachable_digest() -> Sha512Hex {
    panic!("a SHA-512 digest did not print as 128 hex digits")
}

fn digest_of(value: &serde_json::Value) -> Sha512Hex {
    sha512_hex(value.to_string().as_bytes())
}

/// The digest of an inline command.
#[must_use]
pub fn command_digest(request: &CommandRequest) -> Sha512Hex {
    digest_of(&serde_json::json!({
        "session": request.address.session_id.as_str(),
        "action": serde_json::to_value(&request.action).unwrap_or_default(),
        "displayAlias": request.display_alias,
        "senderSequence": request.sender_sequence.map(std::num::NonZeroU64::get),
    }))
}

/// The digest of a staged prompt's manifest: its body by hash, its verb and settings.
#[must_use]
pub fn manifest_digest(request: &BeginStageRequest) -> Sha512Hex {
    digest_of(&serde_json::json!({
        "session": request.address.session_id.as_str(),
        "verb": serde_json::to_value(&request.verb).unwrap_or_default(),
        "settings": serde_json::to_value(&request.settings).unwrap_or_default(),
        "encodedLen": request.encoded_len.get(),
        "sha512": request.sha512_hex.as_str(),
        "mediaType": request.media_type,
        "name": request.name,
        "isText": request.is_text,
        "displayAlias": request.display_alias,
        "senderSequence": request.sender_sequence.map(std::num::NonZeroU64::get),
    }))
}
