//! A loopback TLS Sign-in issuer and the clients that trust it, on one manual clock.

use std::{io, sync::Arc};

use axum::Router;
use central_person_link_client::{FleetCredentialStore, FleetTarget, PersonLinkClient};
use collaboration_central_conformance::signin_fixtures::ORGANIZATION;
use router_clock::{ManualClock, RuntimeClock};
use serde_json::json;
use tokio::{io::AsyncReadExt, net::TcpListener, task::JoinHandle};

use super::PERSON;
use central_person_link_client::test_support::{
    fixture_authority::{ADMIN_AUDIENCE, CLIENT_ID, FixtureCredential, INITIAL_SECONDS, IssuerKey},
    fixture_signin::{TestSignIn, TestTlsListener},
};

pub(crate) struct TestIssuer {
    pub(crate) origin: String,
    certificate: reqwest::Certificate,
    pub(crate) clock: Arc<ManualClock>,
    listener: Option<TestTlsListener>,
    task: Option<JoinHandle<io::Result<()>>>,
}

impl TestIssuer {
    pub(crate) async fn new() -> Self {
        let (listener, certificate) =
            TestTlsListener::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
        let origin = format!("https://{}", listener.tcp.local_addr().unwrap());
        Self {
            origin,
            certificate,
            clock: Arc::new(ManualClock::new(
                chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
            )),
            listener: Some(listener),
            task: None,
        }
    }

    pub(crate) fn serve(&mut self, routes: Router) {
        let listener = self.listener.take().unwrap();
        self.task = Some(tokio::spawn(axum::serve(listener, routes).into_future()));
    }

    /// Accepts each TLS connection, reads the start of its request and closes it unanswered.
    pub(crate) fn hang_up_on_every_request(&mut self) {
        let mut listener = self.listener.take().unwrap();
        self.task = Some(tokio::spawn(async move {
            loop {
                let (mut connection, _) = axum::serve::Listener::accept(&mut listener).await;
                connection.read_u8().await?;
            }
        }));
    }

    pub(crate) fn client(&self, store: Arc<dyn FleetCredentialStore>) -> PersonLinkClient {
        self.client_at(&self.origin, store)
    }

    /// A client whose target names `issuer`, sharing this issuer's clock and trusted root.
    pub(crate) fn client_at(
        &self,
        issuer: &str,
        store: Arc<dyn FleetCredentialStore>,
    ) -> PersonLinkClient {
        self.client_on(self.clock.clone(), issuer, store)
    }

    /// A client that reads time through `clock`, which must follow this issuer's clock.
    pub(crate) fn client_on(
        &self,
        clock: Arc<dyn RuntimeClock>,
        issuer: &str,
        store: Arc<dyn FleetCredentialStore>,
    ) -> PersonLinkClient {
        let target = FleetTarget::from_json(
            &serde_json::to_vec(&json!({
                "issuer": issuer,
                "organizationId": ORGANIZATION,
                "centralAdminAudience": ADMIN_AUDIENCE,
                "centralPublicOrigin": "https://central.example.invalid",
                "ownerFleetCliClientId": CLIENT_ID,
                "ownerCliRedirectUri": "http://127.0.0.1/callback",
            }))
            .unwrap(),
        )
        .unwrap();
        PersonLinkClient::with_trusted_root(target, store, clock, self.certificate.clone()).unwrap()
    }

    /// Token and CLI-token routes without a Central: a CLI-token request that passes
    /// every access-token check is answered `503`, so these cases stop before an upgrade.
    pub(crate) fn refresh_routes(&mut self, credential: Arc<FixtureCredential>) -> Arc<TestSignIn> {
        let signin = TestSignIn::new(
            self.clock.clone(),
            self.origin.clone(),
            None,
            Arc::new(IssuerKey::generate()),
            credential,
            PERSON,
        );
        self.serve(signin.router());
        signin
    }
}

impl Drop for TestIssuer {
    fn drop(&mut self) {
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}
