//! Which key exchange groups a local peer accepts.

use rustls::crypto::SupportedKxGroup;
use rustls::crypto::aws_lc_rs::kx_group;

/// The key exchange groups a peer is willing to select.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PeerKeyExchange {
    /// Only `X25519MLKEM768`: a hybrid-capable server that refuses classical groups.
    HybridOnly,
    /// Only `X25519`: a classical server.
    X25519Only,
    /// Only `secp256r1`: a P-256 server, which the client's first flight never
    /// carries a share for, so it must ask for a HelloRetryRequest.
    Secp256r1Only,
    /// `X25519MLKEM768` and `X25519`: a server that takes whichever the client
    /// offers first, so the client's own preference decides.
    HybridOrX25519,
}

impl PeerKeyExchange {
    pub(crate) fn server_groups(self) -> Vec<&'static dyn SupportedKxGroup> {
        match self {
            Self::HybridOnly => vec![kx_group::X25519MLKEM768],
            Self::X25519Only => vec![kx_group::X25519],
            Self::Secp256r1Only => vec![kx_group::SECP256R1],
            Self::HybridOrX25519 => vec![kx_group::X25519MLKEM768, kx_group::X25519],
        }
    }
}
