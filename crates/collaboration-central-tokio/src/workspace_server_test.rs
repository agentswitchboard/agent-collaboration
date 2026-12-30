use super::TokioWorkspaceServer;
use base64::Engine as _;
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::signin_fixtures as signed;
use collaboration_central_core::{SignInTrustSettings, ticket_key_envelope::KekDocument};
use fleet_contracts::ProvisionOrganization;
use fleet_identity_protocol::OrganizationId;
use router_clock::{RuntimeClock, SystemRuntimeClock};
use std::{os::unix::fs::PermissionsExt as _, sync::Arc};

fn kek_document() -> KekDocument {
    let key = base64::engine::general_purpose::URL_SAFE_NO_PAD.encode([0x55; 32]);
    KekDocument::parse_json(&format!(
        r#"[{{"kek_id":"0195c1e0-0000-7000-8000-000000000001","generation":1,"key_b64url":"{key}","role":"write"}}]"#
    ))
    .unwrap()
}

/// What an organization's first stamp leaves of its first ticket signing key.
async fn genesis_after_first_stamp(ticket_keys: Option<KekDocument>) -> (SqlValue, usize) {
    crate::test_support::install_tls_provider().unwrap();
    let keys = signed::SignInKeys::start().await.unwrap();
    // The server appends /signin.sock. Keep the full path below Darwin's
    // 104-byte limit even with an 87-byte temporary root.
    let folder = tempfile::Builder::new()
        .prefix("")
        .rand_bytes(3)
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let clock: Arc<dyn RuntimeClock> = Arc::new(SystemRuntimeClock::new());
    let server = TokioWorkspaceServer::start(
        folder.path(),
        ([127, 0, 0, 1], 0).into(),
        SignInTrustSettings {
            issuer: signed::ISSUER.into(),
            audience: signed::AUDIENCE.into(),
            admin_audience: signed::ADMIN_AUDIENCE.into(),
            web_link_audience: signed::WEB_LINK_AUDIENCE.into(),
            cli_link_audience: signed::CLI_LINK_AUDIENCE.into(),
            allowed_web_origin: signed::ALLOWED_WEB_ORIGIN.into(),
            machine_audience: signed::MACHINE_AUDIENCE.into(),
            public_origin: signed::PUBLIC_ORIGIN.into(),
            jwks_url: keys.url.clone(),
            service_id: None,
        },
        clock.clone(),
        rustix::process::geteuid().as_raw(),
        ticket_keys,
    )
    .await
    .unwrap();
    let organization_id: OrganizationId = signed::ORGANIZATION.to_owned().try_into().unwrap();
    let central = server.host.central(&organization_id).await.unwrap();
    let stamp = signed::stamp(signed::ORGANIZATION, clock.utc_now().timestamp()).unwrap();
    central
        .provision_organization(&ProvisionOrganization {
            organization_id,
            organization_statement: stamp.try_into().unwrap(),
        })
        .await
        .unwrap();
    let read = async |sql: &'static str| {
        let statement = Statement { sql, args: vec![] };
        let store = central.runtime().statement_host();
        store.read(statement).await.unwrap().rows
    };
    let status = read("SELECT status FROM ticket_signing_genesis_state").await;
    let signing_keys = read("SELECT id FROM ticket_signing_keys").await.len();
    drop(central);
    server.shutdown().await.unwrap();
    keys.shutdown().await.unwrap();
    (status[0][0].clone(), signing_keys)
}

#[tokio::test]
async fn a_server_with_the_operators_key_stages_an_organizations_first_signing_key() {
    let (status, signing_keys) = genesis_after_first_stamp(Some(kek_document())).await;
    assert_ne!(status, SqlValue::Text("pending_stage".to_owned()));
    assert_eq!(signing_keys, 1);
}

#[tokio::test]
async fn a_server_without_it_keeps_waiting_and_signs_nothing() {
    let (status, signing_keys) = genesis_after_first_stamp(None).await;
    assert_eq!(status, SqlValue::Text("pending_stage".to_owned()));
    assert_eq!(signing_keys, 0);
}
