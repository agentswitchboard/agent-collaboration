//! The digest a request id is bound to (R60): the session, the action with its content, target
//! and settings, the display alias and the sender's order. A repeat must match it exactly.

use sha2::{Digest, Sha256};
use switchboard_session_calls::{BeginStageRequest, CommandRequest};
use switchboard_session_payloads::Sha256Hex;

/// The lower-case hex SHA-256 of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> Sha256Hex {
    let digest = Sha256::digest(bytes);
    let text: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    // 32 bytes always print as 64 lower-case hex digits.
    text.parse().unwrap_or_else(|_| unreachable_digest())
}

#[expect(
    clippy::panic,
    reason = "a SHA-256 always prints as 64 lower-case hex digits"
)]
fn unreachable_digest() -> Sha256Hex {
    panic!("a SHA-256 digest did not print as 64 hex digits")
}

fn digest_of(mut value: serde_json::Value) -> Sha256Hex {
    // Feature unification may enable serde_json's insertion order in only one
    // of the two binaries that save and replay a command after a restart.
    value.sort_all_objects();
    sha256_hex(value.to_string().as_bytes())
}

/// The digest of an inline command.
#[must_use]
pub fn command_digest(request: &CommandRequest) -> Sha256Hex {
    digest_of(serde_json::json!({
        "session": request.address.session_id.as_str(),
        "action": serde_json::to_value(&request.action).unwrap_or_default(),
        "displayAlias": request.display_alias,
        "senderSequence": request.sender_sequence.map(std::num::NonZeroU64::get),
    }))
}

/// The digest of a staged prompt's manifest: its body by hash, its verb and settings.
#[must_use]
pub fn manifest_digest(request: &BeginStageRequest) -> Sha256Hex {
    let mut manifest = serde_json::json!({
        "session": request.address.session_id.as_str(),
        "verb": serde_json::to_value(&request.verb).unwrap_or_default(),
        "settings": serde_json::to_value(&request.settings).unwrap_or_default(),
        "encodedLen": request.encoded_len.get(),
        "sha256": request.sha256_hex.as_str(),
        "mediaType": request.media_type,
        "name": request.name,
        "isText": request.is_text,
        "displayAlias": request.display_alias,
        "senderSequence": request.sender_sequence.map(std::num::NonZeroU64::get),
    });
    if !request.attachments.is_empty()
        && let Some(fields) = manifest.as_object_mut()
    {
        fields.insert("attachments".into(), serde_json::json!(request.attachments));
    }
    digest_of(manifest)
}
