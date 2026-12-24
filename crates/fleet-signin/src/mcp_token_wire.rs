//! Compact framing shared by the two MCP profiles. Claims are still untrusted.
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::{Deserialize, de::DeserializeOwned};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct McpTokenHeader {
    alg: String,
    typ: String,
    kid: String,
}

pub(crate) struct McpSignedToken<'a, Claims> {
    pub kid: String,
    pub input: &'a str,
    pub signature: [u8; 64],
    pub claims: Claims,
}

fn decode_segment(segment: &str) -> Option<Vec<u8>> {
    let bytes = URL_SAFE_NO_PAD.decode(segment).ok()?;
    (!bytes.is_empty() && URL_SAFE_NO_PAD.encode(&bytes) == segment).then_some(bytes)
}

impl<'a, Claims: DeserializeOwned> McpSignedToken<'a, Claims> {
    pub fn parse(token: &'a str, expected_type: &str) -> Option<Self> {
        if token.len() > 16_384 || token.starts_with("pcv1.") || token.starts_with("pcv2.") {
            return None;
        }
        let (input, signature) = token.rsplit_once('.')?;
        let (header, payload) = input.split_once('.')?;
        let signature = decode_segment(signature)?.try_into().ok()?;
        let header: McpTokenHeader = serde_json::from_slice(&decode_segment(header)?).ok()?;
        if header.alg != "EdDSA" || header.typ != expected_type || header.kid.is_empty() {
            return None;
        }
        Some(Self {
            kid: header.kid,
            input,
            signature,
            claims: serde_json::from_slice(&decode_segment(payload)?).ok()?,
        })
    }
}
