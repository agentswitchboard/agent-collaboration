//! What a log of the fixture login must never contain.

use serde_json::Value;

/// The first segment of every proof the client signs and every access token the fixture
/// Sign-in issues.
pub const TOKEN_STARTS: [(&str, &str); 2] = [
    ("a DPoP proof", "eyJ0eXAiOiJkcG9wK2p3dC"),
    ("an access token", "eyJ0eXAiOiJhdCtqd3QiL"),
];

/// The secret values of one saved login item.
pub fn login_secrets(item: &Value) -> Vec<String> {
    ["/private_key", "/refresh_token", "/access/token"]
        .into_iter()
        .filter_map(|secret| item.pointer(secret)?.as_str())
        .map(str::to_owned)
        .collect()
}
