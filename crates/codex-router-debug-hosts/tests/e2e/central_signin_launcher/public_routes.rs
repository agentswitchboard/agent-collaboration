//! The launcher's public TCP listener serves the person routes; its private
//! Unix socket serves no WebSocket at all.
use super::{TestResult, child_process::LauncherChild, provision, push_floors};
use collaboration_central_conformance::signin_fixtures as signed;
use futures_util::SinkExt;
use reqwest_websocket::Message;
use signed::person_link::LinkRoute;

#[tokio::test]
async fn public_listener_serves_ws_routes_and_private_socket_serves_no_websocket() -> TestResult {
    let keys = signed::SignInKeys::start().await?;
    let root = tempfile::Builder::new().prefix("slr-").tempdir()?;
    let child = LauncherChild::start(
        &root.path().join("data"),
        &root.path().join("s.sock"),
        &keys,
    )
    .await?;
    let outcome = async {
        let (private, authority) = child.private_endpoint();
        for path in ["ws/web", "ws/cli", "person-link"] {
            signed::check_websocket_route_absent(
                private,
                &format!(
                    "{authority}/v1/organizations/{}/{path}",
                    signed::ORGANIZATION
                ),
            )
            .await?;
        }
        let retired = child
            .route_url(LinkRoute::Machine)
            .replace("/link", "/person-link");
        signed::check_websocket_route_absent(child.public_client(), &retired).await?;

        provision(
            &child,
            signed::ORGANIZATION,
            &signed::stamp(signed::ORGANIZATION, signed::NOW_SECONDS)?,
        )
        .await?;
        push_floors(&child).await?;
        for route in [LinkRoute::Web, LinkRoute::Cli] {
            // `dial` refuses a 101 that names anything but switchboard.v1.
            let mut socket = child
                .open_owner_person_link(route, signed::NOW_SECONDS)
                .await?;
            socket.send(Message::Text("ping".to_owned())).await?;
            if !matches!(
                signed::person_link::read(&mut socket, "Pong").await?,
                Message::Text(text) if text == "pong"
            ) {
                return Err(format!("{route:?}: the admitted socket did not answer").into());
            }
        }
        let owner = signed::Person::owner(signed::ORGANIZATION, signed::NOW_SECONDS)?;
        let bearer = signed::person_link::client_link_bearer(
            &owner,
            LinkRoute::Web,
            signed::NOW_SECONDS,
            100,
            140,
        )?;
        let refused = child
            .public_client()
            .get(child.route_url(LinkRoute::Web))
            .header("origin", "https://elsewhere.invalid")
            .header(
                "sec-websocket-protocol",
                format!("{}, bearer.{bearer}", signed::person_link::LINK_SUBPROTOCOL),
            )
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await?;
        let status = refused.status().as_u16();
        if status != 403 || !refused.bytes().await?.is_empty() {
            return Err(format!("a foreign web Origin expected an empty 403, got {status}").into());
        }
        Ok(())
    }
    .await;
    child.terminate_with_stdin_open().await?;
    outcome
}
