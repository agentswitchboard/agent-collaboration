//! The collaboration API on the Host's listeners: localhost TCP for the models on this Mac,
//! the owner-only `control.sock` for the CLIs and, with remote access on, a second localhost
//! TCP listener that only Tailscale Serve forwards to. The second one keeps other devices'
//! calls apart from local ones: only a local call may name an admitted chat without a token,
//! and the local listener refuses the proxy's host name.
//!
//! The TCP listeners are bound first, so the local URL can be handed to provider launches and
//! the manifest before the Router's dependencies are composed; the socket is bound before the
//! manifest is published. All start serving once the application over those dependencies
//! exists.
use collaboration_mcp::{CollaborationApiConfig, CollaborationApiListener, LoopbackBindAddress};
use collaboration_protocol::McpEndpoint;
use collaboration_runtime::OwnerOnlySocket;
use collaboration_runtime::SocketCleanup;
use std::{io, net::SocketAddr, path::Path};
use tokio::{
    net::{TcpListener, UnixListener},
    task::JoinHandle,
};

/// The bound listeners, not yet serving.
pub(super) struct BoundCollaborationApi {
    listener: TcpListener,
    local_address: SocketAddr,
    proxied: Option<ProxiedListener>,
    service_socket: Option<(UnixListener, SocketCleanup)>,
}

/// The listener the private proxy forwards other devices' calls to.
struct ProxiedListener {
    listener: TcpListener,
    address: SocketAddr,
    authority: collaboration_mcp::ProxyAuthority,
    readiness_proof: collaboration_mcp::ReadinessProof,
}

impl BoundCollaborationApi {
    /// Binds the local listener at `address` and, for a proxy at `proxy_authority`, a second
    /// one on a free port of the same loopback address.
    pub(super) async fn bind(
        address: SocketAddr,
        proxy_authority: Option<collaboration_mcp::ProxyAuthority>,
    ) -> io::Result<Self> {
        let address = LoopbackBindAddress::new(address).map_err(io::Error::other)?;
        let listener = TcpListener::bind(address.socket_addr()).await?;
        let local_address = listener.local_addr()?;
        let proxied = match proxy_authority {
            Some(authority) => {
                let listener = TcpListener::bind((local_address.ip(), 0)).await?;
                let mut secret = [0u8; 32];
                getrandom::fill(&mut secret).map_err(io::Error::other)?;
                Some(ProxiedListener {
                    address: listener.local_addr()?,
                    listener,
                    authority,
                    readiness_proof: collaboration_mcp::ReadinessProof::from_random_bytes(secret),
                })
            }
            None => None,
        };
        Ok(Self {
            listener,
            local_address,
            proxied,
            service_socket: None,
        })
    }

    /// Binds the owner-only service socket the CLIs reach the API on.
    pub(super) fn with_service_socket(mut self, path: &Path) -> io::Result<Self> {
        self.service_socket = Some(OwnerOnlySocket::bind(path)?.into_parts());
        Ok(self)
    }

    /// The localhost URL models reach `endpoint` on.
    pub(super) fn url(&self, endpoint: McpEndpoint) -> String {
        format!("http://{}{}", self.local_address, endpoint.path())
    }

    /// The same addresses, for the settings of the programs on this Mac.
    pub(super) fn router_endpoints(&self) -> switchboard_harness_baseline::RouterEndpoints {
        crate::provider_mcp_servers::router_endpoints(self.local_address)
    }

    /// The manifest's selectors for the three endpoints on the TCP listener.
    pub(super) fn mcp_selectors(&self) -> collaboration_protocol::McpEndpointSelectors {
        let selector = |endpoint| collaboration_protocol::McpSelector {
            transport: collaboration_protocol::McpTransport::StreamableHttp,
            url: self.url(endpoint),
        };
        collaboration_protocol::McpEndpointSelectors {
            session: selector(McpEndpoint::Session),
            coordination: selector(McpEndpoint::Coordination),
            workspace: selector(McpEndpoint::Workspace),
        }
    }

    /// Where the private proxy forwards to, and the in-memory readiness proof for it,
    /// when the Host was given a proxy authority.
    pub(super) fn proxied_address(&self) -> Option<SocketAddr> {
        self.proxied.as_ref().map(|proxied| proxied.address)
    }

    pub(super) fn proxied_readiness_proof(&self) -> Option<collaboration_mcp::ReadinessProof> {
        self.proxied
            .as_ref()
            .map(|proxied| proxied.readiness_proof.clone())
    }

    /// Serves the API on every bound listener until the configuration's shutdown token is
    /// cancelled. `local_callers` tells the callers of the local one apart.
    pub(super) fn serve(
        self,
        broker: Option<super::broker_composition::BrokerServing>,
        supervised: &mut tokio::task::JoinSet<io::Result<()>>,
        config: &CollaborationApiConfig,
        local_callers: collaboration_mcp::LocalCallers,
    ) -> ServedCollaborationApi {
        let allow_switchboard_ticket = broker.is_none();
        let loopback = collaboration_mcp::collaboration_api_router(
            config,
            CollaborationApiListener::LoopbackTcp {
                allow_switchboard_ticket,
                address: self.local_address,
            },
        );
        if let Some(serving) = broker {
            let bound = serving.bound;
            let daemon = collaboration_mcp::collaboration_api_router(
                config,
                CollaborationApiListener::DaemonMcpUnixSocket,
            );
            supervised.spawn(collaboration_mcp::serve_collaboration_api(
                bound.mcp,
                daemon,
                config.shutdown.clone(),
            ));
            supervised.spawn(bound.server.serve(config.shutdown.clone()));
            let shutdown = config.shutdown.clone();
            supervised.spawn(async move {
                bound.bindings.run(serving.directory, shutdown).await;
                Ok(())
            });
        }
        let mut tasks = vec![tokio::spawn(
            collaboration_mcp::serve_local_collaboration_api(
                self.listener,
                loopback,
                local_callers,
                config.shutdown.clone(),
            ),
        )];
        if let Some(proxied) = self.proxied {
            let forwarded = collaboration_mcp::collaboration_api_router(
                config,
                CollaborationApiListener::ProxiedLoopbackTcp {
                    allow_switchboard_ticket,
                    address: proxied.address,
                    proxy_authority: proxied.authority,
                    readiness_proof: Some(proxied.readiness_proof),
                },
            );
            tasks.push(tokio::spawn(collaboration_mcp::serve_collaboration_api(
                proxied.listener,
                forwarded,
                config.shutdown.clone(),
            )));
        }
        let mut cleanup = None;
        if let Some((listener, socket_cleanup)) = self.service_socket {
            let socket = collaboration_mcp::collaboration_api_router(
                config,
                CollaborationApiListener::UnixSocket,
            );
            tasks.push(tokio::spawn(collaboration_mcp::serve_collaboration_api(
                listener,
                socket,
                config.shutdown.clone(),
            )));
            cleanup = Some(socket_cleanup);
        }
        ServedCollaborationApi {
            local_address: self.local_address,
            tasks,
            _socket_cleanup: cleanup,
        }
    }
}

/// The serving tasks; they end only when shutdown is cancelled or a listener fails.
pub(super) struct ServedCollaborationApi {
    local_address: SocketAddr,
    tasks: Vec<JoinHandle<io::Result<()>>>,
    _socket_cleanup: Option<SocketCleanup>,
}

impl ServedCollaborationApi {
    pub(super) const fn local_address(&self) -> SocketAddr {
        self.local_address
    }

    /// Resolves only when a listener stops on its own.
    pub(super) async fn failure(&mut self) -> io::Error {
        if self.tasks.is_empty() {
            return std::future::pending().await;
        }
        let (result, index, _) = futures_util::future::select_all(self.tasks.iter_mut()).await;
        drop(self.tasks.remove(index));
        match result {
            Ok(Err(error)) => error,
            Ok(Ok(())) => io::Error::other("collaboration API listener stopped unexpectedly"),
            Err(error) => io::Error::other(error.to_string()),
        }
    }

    /// Waits for the listeners to stop after shutdown and for their cancelled calls to settle.
    pub(super) async fn stopped(&mut self) -> io::Result<()> {
        let mut first_failure = None;
        for task in self.tasks.drain(..) {
            let result = task
                .await
                .map_err(|error| io::Error::other(error.to_string()))
                .and_then(|result| result);
            if let Err(error) = result {
                first_failure.get_or_insert(error);
            }
        }
        first_failure.map_or(Ok(()), Err)
    }
}

#[cfg(test)]
#[path = "collaboration_api_serving_test.rs"]
mod tests;
