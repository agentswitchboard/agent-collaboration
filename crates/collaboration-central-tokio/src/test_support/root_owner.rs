//! Central opened over an existing fixture root by a process that is now its
//! only owner: a crash-cut child, or an uncut control over a byte copy.

use super::{ServedLink, open_host};
use crate::{OrganizationSignInLink, TokioWorkspaceHost};
use collaboration_central_conformance::{ConformanceResult as Result, signin_fixtures as signed};
use router_clock::ManualClock;
use std::{
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
};

/// The root owner's private sign-in socket under the fixture root.
const OWNER_SIGNIN_SOCKET: &str = "o";

/// Owns the stores under one existing fixture root, its private sign-in socket
/// and a public link listener at a fresh loopback address.
pub struct RootOwner {
    pub host: Arc<TokioWorkspaceHost>,
    pub signin_socket: PathBuf,
    signin_link: Option<OrganizationSignInLink>,
    served: Option<ServedLink>,
    address: SocketAddr,
    keys: signed::SignInKeys,
}

impl RootOwner {
    /// Opens the stores a [`super::MachineLinkFixture`] left under `root`, with
    /// the fixture's fixed sign-in keys served from a fresh listener.
    pub async fn open(root: &Path, clock: Arc<ManualClock>) -> Result<Self> {
        let keys = signed::SignInKeys::start().await?;
        let host = open_host(root, clock, &keys, false).await?;
        // Not the fixture's socket: a killed owner leaves its socket file
        // behind, and the fixture binds its own path again on restart. One
        // byte, like the fixture's, so a deep `TMPDIR` stays under `SUN_LEN`.
        let signin_socket = root.join(OWNER_SIGNIN_SOCKET);
        let signin_link = OrganizationSignInLink::start(host.clone(), &signin_socket)?;
        let listener = tokio::net::TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], 0))).await?;
        let address = listener.local_addr()?;
        let served = ServedLink::serve(host.clone(), listener);
        Ok(Self {
            host,
            signin_socket,
            signin_link: Some(signin_link),
            served: Some(served),
            address,
            keys,
        })
    }

    /// HTTP origin of the public link listener.
    pub fn origin(&self) -> String {
        format!("http://{}", self.address)
    }

    pub async fn close(mut self) -> Result<()> {
        let serving = match self.served.take() {
            Some(served) => served.stop().await,
            None => Ok(()),
        };
        let signin = match self.signin_link.take() {
            Some(signin) => signin.shutdown().await,
            None => Ok(()),
        };
        self.host.close().await;
        let keys = self.keys.shutdown().await;
        serving?;
        signin?;
        keys
    }
}
