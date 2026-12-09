//! The four peers every dialer is proven against, and what each must observe.

use std::future::Future;
use std::net::SocketAddr;

use rustls::NamedGroup;

use crate::peer_application::{PeerApplication, PeerRequest};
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

    /// Runs `dial` once per mode, in [`MATRIX_MODES`] order, against that
    /// mode's peer. `dial` must build its client fresh (so no key-share hint
    /// or session carries over from another mode) and finish one application
    /// exchange before it returns.
    ///
    /// A mode is proven when `dial` succeeded, the peer accepted at least one
    /// connection, every accepted connection passes
    /// [`PeerKeyExchange::expect_production_handshake`], and the peer answered
    /// at least one request.
    ///
    /// # Errors
    ///
    /// Returns the first mode that is not proven, with the reason.
    pub async fn prove_each<Dial, Dialing, DialError>(
        &self,
        mut dial: Dial,
    ) -> Result<Vec<ProvenCase>, MatrixCaseError>
    where
        Dial: FnMut(PeerKeyExchange, PeerEndpoint) -> Dialing,
        Dialing: Future<Output = Result<(), DialError>>,
        DialError: std::fmt::Display,
    {
        let mut proven = Vec::with_capacity(self.peers.len());
        for (mode, peer) in self.peers() {
            let endpoint = PeerEndpoint {
                address: peer.address(),
            };
            dial(mode, endpoint)
                .await
                .map_err(|error| MatrixCaseError::Dial {
                    mode,
                    reason: error.to_string(),
                })?;
            let observations = peer.drain_observations();
            if observations.is_empty() {
                return Err(MatrixCaseError::NoConnection { mode });
            }
            for (index, observation) in observations.iter().enumerate() {
                mode.expect_production_handshake(observation)
                    .map_err(|source| MatrixCaseError::Handshake {
                        mode,
                        index,
                        source,
                    })?;
            }
            let requests = peer.drain_requests();
            if requests.is_empty() {
                return Err(MatrixCaseError::NoApplicationExchange { mode });
            }
            proven.push(ProvenCase {
                mode,
                observations,
                requests,
            });
        }
        Ok(proven)
    }
}

/// Where one matrix peer listens, handed to a dial.
#[derive(Clone, Copy, Debug)]
pub struct PeerEndpoint {
    address: SocketAddr,
}

impl PeerEndpoint {
    /// The loopback address.
    #[must_use]
    pub const fn address(&self) -> SocketAddr {
        self.address
    }

    /// `https://127.0.0.1:<port><path>`.
    #[must_use]
    pub fn https_url(&self, path: &str) -> String {
        format!("https://127.0.0.1:{}{path}", self.address.port())
    }

    /// `wss://127.0.0.1:<port><path>`.
    #[must_use]
    pub fn wss_url(&self, path: &str) -> String {
        format!("wss://127.0.0.1:{}{path}", self.address.port())
    }
}

/// What one mode's peer saw while a dial was proven against it.
#[derive(Clone, Debug)]
pub struct ProvenCase {
    /// The peer's mode.
    pub mode: PeerKeyExchange,
    /// Every connection the peer accepted, each already checked.
    pub observations: Vec<ConnectionObservation>,
    /// Every request the peer answered.
    pub requests: Vec<PeerRequest>,
}

/// Why a mode was not proven.
#[derive(Debug, thiserror::Error)]
pub enum MatrixCaseError {
    /// The dial itself failed.
    #[error("{mode:?}: dial failed: {reason}")]
    Dial {
        /// Peer mode.
        mode: PeerKeyExchange,
        /// The dial's error.
        reason: String,
    },
    /// The peer accepted no connection.
    #[error("{mode:?}: the peer accepted no connection")]
    NoConnection {
        /// Peer mode.
        mode: PeerKeyExchange,
    },
    /// A connection's handshake differed from what the mode requires.
    #[error("{mode:?}: connection {index}: {source}")]
    Handshake {
        /// Peer mode.
        mode: PeerKeyExchange,
        /// Zero-based accepted-connection position.
        index: usize,
        /// How it differed.
        source: HandshakeExpectationError,
    },
    /// The peer answered no request, so no application exchange completed.
    #[error("{mode:?}: the peer answered no request")]
    NoApplicationExchange {
        /// Peer mode.
        mode: PeerKeyExchange,
    },
}
