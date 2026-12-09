//! A local TLS 1.3 server that records each accepted handshake.

use std::net::SocketAddr;
use std::sync::Arc;

use hyper::service::service_fn;
use hyper_util::rt::{TokioExecutor, TokioIo};
use rustls::NamedGroup;
use rustls::crypto::CryptoProvider;
use rustls::crypto::aws_lc_rs;
use rustls::server::NoServerSessionStorage;
use tokio::net::TcpListener;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinHandle;
use tokio_rustls::TlsAcceptor;

use crate::handshake_records::HandshakeTranscript;
use crate::peer_application::{PeerApplication, PeerRequest, answer_request};
use crate::peer_identity::PeerIdentity;
use crate::peer_key_exchange::PeerKeyExchange;
use crate::recording_stream::{RecordedBytes, RecordingStream};

/// How a local peer is set up.
#[derive(Clone, Debug)]
pub struct TlsPeerConfig {
    /// Groups the peer accepts.
    pub key_exchange: PeerKeyExchange,
    /// ALPN protocols the peer offers, in its order (empty means none).
    pub alpn_protocols: Vec<Vec<u8>>,
    /// Certificate the peer presents.
    pub identity: PeerIdentity,
}

impl TlsPeerConfig {
    /// A peer offering HTTP/1.1 only.
    #[must_use]
    pub fn http1(key_exchange: PeerKeyExchange, identity: PeerIdentity) -> Self {
        Self {
            key_exchange,
            alpn_protocols: vec![b"http/1.1".to_vec()],
            identity,
        }
    }

    /// A peer offering HTTP/2 first, then HTTP/1.1.
    #[must_use]
    pub fn http2_preferred(key_exchange: PeerKeyExchange, identity: PeerIdentity) -> Self {
        Self {
            key_exchange,
            alpn_protocols: vec![b"h2".to_vec(), b"http/1.1".to_vec()],
            identity,
        }
    }
}

/// What the peer saw on one accepted connection.
#[derive(Clone, Debug)]
pub struct ConnectionObservation {
    /// The group the server's TLS stack negotiated.
    pub negotiated_group: Option<NamedGroup>,
    /// The ALPN protocol agreed, if any.
    pub alpn_protocol: Option<Vec<u8>>,
    /// The hellos read off this connection's raw bytes.
    pub transcript: HandshakeTranscript,
    /// Why the handshake failed, when it did.
    pub handshake_error: Option<String>,
}

/// A handshake that did not go the way a test required.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub enum HandshakeExpectationError {
    /// The handshake failed.
    #[error("handshake failed: {0}")]
    HandshakeFailed(String),
    /// A different group was negotiated.
    #[error("negotiated {observed:?}, expected {expected:?}")]
    WrongGroup {
        /// Group required.
        expected: NamedGroup,
        /// Group negotiated.
        observed: Option<NamedGroup>,
    },
    /// The number of `ClientHello`s was not what the path requires.
    #[error("saw {observed} ClientHello messages, expected {expected}")]
    ClientHelloCount {
        /// Count required.
        expected: usize,
        /// Count seen.
        observed: usize,
    },
    /// The number of HelloRetryRequests was not what the path requires.
    #[error("saw {observed} HelloRetryRequest messages, expected {expected}")]
    RetryCount {
        /// Count required.
        expected: usize,
        /// Count seen.
        observed: usize,
    },
    /// The first `ClientHello` already carried a share for the retried group.
    #[error("first ClientHello already carried a {0:?} key share")]
    FirstHelloAlreadyShared(NamedGroup),
    /// A `ClientHello` lacked a share it needed.
    #[error("ClientHello {index} carried no {group:?} key share")]
    MissingShare {
        /// Zero-based `ClientHello` position.
        index: usize,
        /// Group whose share is missing.
        group: NamedGroup,
    },
    /// A `ServerHello` named another group.
    #[error("ServerHello {index} selected {observed:?}, expected {expected:?}")]
    ServerSelected {
        /// Zero-based `ServerHello` position.
        index: usize,
        /// Group required.
        expected: NamedGroup,
        /// Group selected.
        observed: Option<NamedGroup>,
    },
}

impl ConnectionObservation {
    /// The handshake succeeded with `group`, whatever path it took.
    ///
    /// # Errors
    ///
    /// Names the first way the handshake differs.
    pub fn expect_negotiated(&self, group: NamedGroup) -> Result<(), HandshakeExpectationError> {
        if let Some(error) = &self.handshake_error {
            return Err(HandshakeExpectationError::HandshakeFailed(error.clone()));
        }
        if self.negotiated_group != Some(group) {
            return Err(HandshakeExpectationError::WrongGroup {
                expected: group,
                observed: self.negotiated_group,
            });
        }
        Ok(())
    }

    /// The client's first flight already carried a `group` share and the server
    /// selected it at once: one `ClientHello`, no retry.
    ///
    /// # Errors
    ///
    /// Names the first way the handshake differs.
    pub fn expect_selected_without_retry(
        &self,
        group: NamedGroup,
    ) -> Result<(), HandshakeExpectationError> {
        self.expect_negotiated(group)?;
        let transcript = &self.transcript;
        expect_count(transcript.client_hellos.len(), 1, |expected, observed| {
            HandshakeExpectationError::ClientHelloCount { expected, observed }
        })?;
        expect_count(
            transcript.hello_retry_request_count(),
            0,
            |expected, observed| HandshakeExpectationError::RetryCount { expected, observed },
        )?;
        expect_share(transcript, 0, group)?;
        expect_server_selected(transcript, 0, group)
    }

    /// On this one connection: the first `ClientHello` had no `group` share, the
    /// server sent a HelloRetryRequest for `group`, the second `ClientHello`
    /// carried a `group` share, and the server selected `group`.
    ///
    /// # Errors
    ///
    /// Names the first way the handshake differs.
    pub fn expect_hello_retry_to(
        &self,
        group: NamedGroup,
    ) -> Result<(), HandshakeExpectationError> {
        self.expect_negotiated(group)?;
        let transcript = &self.transcript;
        expect_count(
            transcript.hello_retry_request_count(),
            1,
            |expected, observed| HandshakeExpectationError::RetryCount { expected, observed },
        )?;
        expect_count(transcript.client_hellos.len(), 2, |expected, observed| {
            HandshakeExpectationError::ClientHelloCount { expected, observed }
        })?;
        if transcript
            .client_hellos
            .first()
            .is_some_and(|hello| hello.key_share_groups.contains(&group))
        {
            return Err(HandshakeExpectationError::FirstHelloAlreadyShared(group));
        }
        if !transcript
            .server_hellos
            .first()
            .is_some_and(|hello| hello.is_hello_retry_request)
        {
            return Err(HandshakeExpectationError::RetryCount {
                expected: 1,
                observed: 0,
            });
        }
        expect_server_selected(transcript, 0, group)?;
        expect_share(transcript, 1, group)?;
        expect_server_selected(transcript, 1, group)
    }

    /// What a dialer using the production provider, with fresh TLS state, must
    /// show on its connection to a peer of `mode`:
    /// - hybrid-only and hybrid-or-X25519: `X25519MLKEM768` on the first flight;
    /// - X25519-only: `X25519`;
    /// - secp256r1-only: one HelloRetryRequest to `secp256r1` on the same connection.
    ///
    /// # Errors
    ///
    /// Names the first way the handshake differs.
    pub fn expect_production_handshake(
        &self,
        mode: PeerKeyExchange,
    ) -> Result<(), HandshakeExpectationError> {
        match mode {
            PeerKeyExchange::HybridOnly | PeerKeyExchange::HybridOrX25519 => {
                self.expect_selected_without_retry(NamedGroup::X25519MLKEM768)
            }
            PeerKeyExchange::X25519Only => self.expect_negotiated(NamedGroup::X25519),
            PeerKeyExchange::Secp256r1Only => self.expect_hello_retry_to(NamedGroup::secp256r1),
        }
    }
}

fn expect_count(
    observed: usize,
    expected: usize,
    error: impl FnOnce(usize, usize) -> HandshakeExpectationError,
) -> Result<(), HandshakeExpectationError> {
    if observed == expected {
        Ok(())
    } else {
        Err(error(expected, observed))
    }
}

fn expect_share(
    transcript: &HandshakeTranscript,
    index: usize,
    group: NamedGroup,
) -> Result<(), HandshakeExpectationError> {
    if transcript
        .client_hellos
        .get(index)
        .is_some_and(|hello| hello.key_share_groups.contains(&group))
    {
        Ok(())
    } else {
        Err(HandshakeExpectationError::MissingShare { index, group })
    }
}

fn expect_server_selected(
    transcript: &HandshakeTranscript,
    index: usize,
    group: NamedGroup,
) -> Result<(), HandshakeExpectationError> {
    let observed = transcript
        .server_hellos
        .get(index)
        .and_then(|hello| hello.selected_group);
    if observed == Some(group) {
        Ok(())
    } else {
        Err(HandshakeExpectationError::ServerSelected {
            index,
            expected: group,
            observed,
        })
    }
}

/// A peer could not start.
#[derive(Debug, thiserror::Error)]
pub enum TlsPeerError {
    /// The loopback listener could not bind.
    #[error("bind loopback listener: {0}")]
    Bind(#[from] std::io::Error),
    /// The TLS server configuration was rejected.
    #[error("TLS server configuration: {0}")]
    Configuration(#[from] rustls::Error),
}

/// A running local TLS 1.3 peer on `127.0.0.1`. Stops when dropped.
pub struct LocalTlsPeer {
    address: SocketAddr,
    observations: Mutex<mpsc::UnboundedReceiver<ConnectionObservation>>,
    requests: Mutex<mpsc::UnboundedReceiver<PeerRequest>>,
    accept_task: JoinHandle<()>,
}

impl LocalTlsPeer {
    /// Starts a peer that answers every request with `application`.
    ///
    /// The peer speaks TLS 1.3 only, issues no session tickets and keeps no
    /// session cache, so every connection is a full handshake.
    ///
    /// # Errors
    ///
    /// Returns [`TlsPeerError`] when the listener or TLS configuration fails.
    pub async fn start(
        config: TlsPeerConfig,
        application: PeerApplication,
    ) -> Result<Self, TlsPeerError> {
        let provider = CryptoProvider {
            kx_groups: config.key_exchange.server_groups(),
            ..aws_lc_rs::default_provider()
        };
        let (chain, key) = config.identity.server_chain();
        let mut server = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_no_client_auth()
            .with_single_cert(chain, key)?;
        server.alpn_protocols = config.alpn_protocols;
        server.session_storage = Arc::new(NoServerSessionStorage {});
        server.send_tls13_tickets = 0;
        let acceptor = TlsAcceptor::from(Arc::new(server));
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let (observation_sender, observations) = mpsc::unbounded_channel();
        let (request_sender, requests) = mpsc::unbounded_channel();
        let accept_task = tokio::spawn(async move {
            while let Ok((tcp, _client)) = listener.accept().await {
                tokio::spawn(serve_connection(
                    tcp,
                    acceptor.clone(),
                    Arc::clone(&application),
                    observation_sender.clone(),
                    request_sender.clone(),
                ));
            }
        });
        Ok(Self {
            address,
            observations: Mutex::new(observations),
            requests: Mutex::new(requests),
            accept_task,
        })
    }

    /// The loopback address the peer listens on.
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

    /// Waits for the next accepted connection's handshake observation.
    pub async fn next_observation(&self) -> Option<ConnectionObservation> {
        self.observations.lock().await.recv().await
    }

    /// Waits for the next request the peer answered.
    pub async fn next_request(&self) -> Option<PeerRequest> {
        self.requests.lock().await.recv().await
    }

    /// Every handshake observation queued so far, without waiting. Use once the
    /// client has received every answer: each observation is queued before its
    /// connection serves a request.
    #[must_use]
    pub fn drain_observations(&self) -> Vec<ConnectionObservation> {
        let mut drained = Vec::new();
        if let Ok(mut observations) = self.observations.try_lock() {
            while let Ok(observation) = observations.try_recv() {
                drained.push(observation);
            }
        }
        drained
    }

    /// Every request queued so far, without waiting. Use once the client has
    /// received every answer: each request is queued before it is answered.
    #[must_use]
    pub fn drain_requests(&self) -> Vec<PeerRequest> {
        let mut drained = Vec::new();
        if let Ok(mut requests) = self.requests.try_lock() {
            while let Ok(request) = requests.try_recv() {
                drained.push(request);
            }
        }
        drained
    }
}

impl Drop for LocalTlsPeer {
    fn drop(&mut self) {
        self.accept_task.abort();
    }
}

async fn serve_connection(
    tcp: tokio::net::TcpStream,
    acceptor: TlsAcceptor,
    application: PeerApplication,
    observations: mpsc::UnboundedSender<ConnectionObservation>,
    requests: mpsc::UnboundedSender<PeerRequest>,
) {
    let recorded = RecordedBytes::default();
    let accepted = acceptor
        .accept(RecordingStream::new(tcp, recorded.clone()))
        .await;
    let (from_client, from_server) = recorded.snapshot();
    let transcript = HandshakeTranscript::from_connection_bytes(&from_client, &from_server);
    let tls = match accepted {
        Ok(tls) => tls,
        Err(error) => {
            let _receiver_gone = observations.send(ConnectionObservation {
                negotiated_group: None,
                alpn_protocol: None,
                transcript,
                handshake_error: Some(error.to_string()),
            });
            return;
        }
    };
    let (_, connection) = tls.get_ref();
    let _receiver_gone = observations.send(ConnectionObservation {
        negotiated_group: connection
            .negotiated_key_exchange_group()
            .map(|group| group.name()),
        alpn_protocol: connection.alpn_protocol().map(<[u8]>::to_vec),
        transcript,
        handshake_error: None,
    });
    let service = service_fn(move |request| {
        answer_request(request, Arc::clone(&application), requests.clone())
    });
    let _connection_closed = hyper_util::server::conn::auto::Builder::new(TokioExecutor::new())
        .serve_connection_with_upgrades(TokioIo::new(tls), service)
        .await;
}
