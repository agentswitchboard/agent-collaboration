//! A test-owned loopback gate relays only the connection the enclosing step allows.

use std::{future::Future, net::SocketAddr};

use collaboration_central_tokio::test_support::MachineLinkFixture;
use switchboard_central_link::DialAddress;
use tokio::{
    io::copy_bidirectional,
    net::{TcpListener, TcpStream},
};

pub(super) struct CentralSocketGate {
    listener: TcpListener,
    upstream: SocketAddr,
    dial_address: DialAddress,
}

impl CentralSocketGate {
    pub(super) async fn bind(central: &MachineLinkFixture) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind link gate");
        let listen_addr = listener.local_addr().expect("link gate address");
        let origin = central.origin();
        let upstream = origin
            .strip_prefix("http://")
            .expect("fixture Central is HTTP")
            .parse()
            .expect("fixture Central loopback address");
        let url = central.url(central.organization_id.as_str()).replacen(
            &origin,
            &format!("ws://{listen_addr}"),
            1,
        );
        Self {
            listener,
            upstream,
            dial_address: DialAddress::test_loopback(&url).expect("gated Central address"),
        }
    }

    pub(super) fn dial_address(&self) -> DialAddress {
        self.dial_address.clone()
    }

    /// Open the gate for one real connection. Drop both sockets when the step finishes.
    pub(super) async fn forward_while<Output>(&self, step: impl Future<Output = Output>) -> Output {
        let (mut mac, _) = self
            .listener
            .accept()
            .await
            .expect("accept Mac's Central connection");
        let mut central = TcpStream::connect(self.upstream)
            .await
            .expect("connect to Central");
        tokio::select! {
            result = step => result,
            closed = copy_bidirectional(&mut mac, &mut central) => {
                panic!("Central connection closed before the read completed: {closed:?}");
            }
        }
    }
}
