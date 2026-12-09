//! The four peers every dialer is proven against, and what each must observe.

use rustls::NamedGroup;

use crate::peer_application::PeerApplication;
use crate::peer_identity::PeerIdentity;
use crate::peer_key_exchange::PeerKeyExchange;
use crate::tls_peer::{
    ConnectionObservation, HandshakeExpectationError, LocalTlsPeer, TlsPeerConfig, TlsPeerError,
};

/// Every key exchange mode a production dialer must handle, in proof order.
pub const MATRIX_MODES: [PeerKeyExchange; 4] = [
    PeerKeyExchange::HybridOnly,
    PeerKeyExchange::HybridOrX25519,
    PeerKeyExchange::X25519Only,
    PeerKeyExchange::Secp256r1Only,
];

impl PeerKeyExchange {
    /// What a dialer using the production provider, with fresh TLS state, must
    /// show on its connection to a peer of this mode:
    /// - hybrid-only and hybrid-or-X25519: `X25519MLKEM768` on the first flight;
    /// - X25519-only: `X25519`;
    /// - secp256r1-only: one HelloRetryRequest to `secp256r1` on the same connection.
    ///
    /// # Errors
    ///
    /// Names the first way the handshake differs.
    pub fn expect_production_handshake(
        self,
        observation: &ConnectionObservation,
    ) -> Result<(), HandshakeExpectationError> {
        match self {
            Self::HybridOnly | Self::HybridOrX25519 => {
                observation.expect_selected_without_retry(NamedGroup::X25519MLKEM768)
            }
            Self::X25519Only => observation.expect_negotiated(NamedGroup::X25519),
            Self::Secp256r1Only => observation.expect_hello_retry_to(NamedGroup::secp256r1),
        }
    }
}

/// One running peer per [`MATRIX_MODES`] entry, sharing one identity.
pub struct KeyExchangeMatrix {
    identity: PeerIdentity,
    peers: Vec<(PeerKeyExchange, LocalTlsPeer)>,
}

impl KeyExchangeMatrix {
    /// Starts the four peers, each offering `alpn_protocols` and answering with
    /// `application`.
    ///
    /// # Errors
    ///
    /// Returns [`TlsPeerError`] when a peer cannot start.
    pub async fn start(
        alpn_protocols: &[&[u8]],
        application: PeerApplication,
    ) -> Result<Self, TlsPeerError> {
        let identity = PeerIdentity::generate().map_err(|error| {
            TlsPeerError::Bind(std::io::Error::other(format!("peer identity: {error}")))
        })?;
        let mut peers = Vec::with_capacity(MATRIX_MODES.len());
        for mode in MATRIX_MODES {
            let config = TlsPeerConfig {
                key_exchange: mode,
                alpn_protocols: alpn_protocols.iter().map(|alpn| alpn.to_vec()).collect(),
                identity: identity.clone(),
            };
            peers.push((
                mode,
                LocalTlsPeer::start(config, std::sync::Arc::clone(&application)).await?,
            ));
        }
        Ok(Self { identity, peers })
    }

    /// The certificate every peer presents.
    #[must_use]
    pub const fn identity(&self) -> &PeerIdentity {
        &self.identity
    }

    /// Each mode with its running peer, in [`MATRIX_MODES`] order.
    pub fn peers(&self) -> impl Iterator<Item = (PeerKeyExchange, &LocalTlsPeer)> {
        self.peers.iter().map(|(mode, peer)| (*mode, peer))
    }
}
