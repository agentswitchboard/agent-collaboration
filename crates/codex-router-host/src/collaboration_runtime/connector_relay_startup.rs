//! Wires the connector relay of a Router that runs with accounts.

use std::{io, sync::Arc};
use switchboard_connector_relay::{
    ConnectorRelay, ConnectorRelayPorts, EnrolledMac, HttpsConnectorPortal,
    HttpsSessionConnectorTokens,
};
use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;

pub(super) fn compose(
    accounts_on: bool,
    system: Option<&switchboard_message_system::MessageSystem>,
    registration: &super::managed_codex_composition::RegistrationSlot,
    clock: &Arc<dyn router_clock::RuntimeClock>,
    shutdown: &CancellationToken,
    tasks: &mut JoinSet<io::Result<()>>,
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))] stand_ins: Option<
        super::message_startup::HostConnectorServersFixture,
    >,
) -> io::Result<Option<ConnectorRelay>> {
    let (true, Some(system)) = (accounts_on, system) else {
        return Ok(None);
    };
    let session_tokens =
        HttpsSessionConnectorTokens::new(clock.clone()).map_err(io::Error::other)?;
    let portal = HttpsConnectorPortal::new().map_err(io::Error::other)?;
    #[cfg(all(debug_assertions, feature = "runtime-test-support"))]
    let (session_tokens, portal) = match stand_ins {
        Some(servers) => {
            let certificate = servers.certificate_pem.as_bytes();
            let origin = servers.sign_in_origin.parse().map_err(io::Error::other)?;
            (
                HttpsSessionConnectorTokens::trusting(clock.clone(), certificate)
                    .map_err(io::Error::other)?
                    .at(origin),
                HttpsConnectorPortal::trusting(certificate).map_err(io::Error::other)?,
            )
        }
        None => (session_tokens, portal),
    };
    let mac = Arc::new(EnrolledMac::new(
        system.central_calls(),
        registration.clone(),
    ));
    let relay = ConnectorRelay::new(ConnectorRelayPorts {
        sessions: mac.clone(),
        machine_tokens: mac,
        session_tokens: Arc::new(session_tokens),
        portal: Arc::new(portal),
        clock: clock.clone(),
    });
    let (watching, stop) = (relay.clone(), shutdown.clone());
    tasks.spawn(async move {
        tokio::select! {
            () = stop.cancelled() => {}
            () = watching.discard_tokens_of_ended_sessions() => {}
        }
        Ok(())
    });
    Ok(Some(relay))
}
