//! In-memory readiness proof shared between a Host's Tailscale exposure probe and
//! its own `ProxiedLoopbackTcp` listener. Valid only for `tools/list` and
//! `tools/call("endpoints_list")` on `/mcp/session`.

use std::fmt;
use std::sync::Arc;

/// HTTP header carrying the Host's in-memory readiness proof.
pub const READINESS_PROOF_HEADER: &str = "x-switchboard-readiness-proof";

/// Opaque 256-bit in-memory proof minted at Host startup for its own readiness check.
#[derive(Clone)]
pub struct ReadinessProof {
    encoded: Arc<str>,
}

impl ReadinessProof {
    /// Builds a proof from 32 caller-generated CSPRNG bytes.
    #[must_use]
    pub fn from_random_bytes(bytes: [u8; 32]) -> Self {
        let mut hex = String::with_capacity(64);
        for byte in bytes {
            use std::fmt::Write as _;
            let _ = write!(&mut hex, "{byte:02x}");
        }
        Self {
            encoded: Arc::from(hex),
        }
    }

    /// Header value sent by the Host's own readiness check.
    #[must_use]
    pub fn header_value(&self) -> &str {
        &self.encoded
    }

    /// Constant-time comparison against a presented header value.
    #[must_use]
    pub fn matches(&self, candidate: &str) -> bool {
        use subtle::ConstantTimeEq as _;
        bool::from(self.encoded.as_bytes().ct_eq(candidate.as_bytes()))
    }
}

impl fmt::Debug for ReadinessProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ReadinessProof([redacted])")
    }
}
