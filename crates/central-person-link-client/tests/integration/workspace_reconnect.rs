use std::{sync::Arc, time::Duration};

use axum::{Json, routing::get};
use central_link_protocol::PersonLinkCloseCode;
use central_person_link_client::{FleetTarget, PersonLinkClient};
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, fresh_request_id,
    person_link::{create_workspace_on_person_link, dial},
};
use collaboration_central_core::{SignInTrustSettings, organization_signin_router};
use collaboration_central_tokio::{TokioWorkspaceHost, WorkspaceLink};
use fleet_contracts::ProvisionOrganization;
use router_clock::ManualClock;
use serde_json::json;
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use super::{PERSON, owner_signin_on_central::OwnerSignInOnCentral};
use central_person_link_client::test_support::{
    fixture_authority::{
        ADMIN_AUDIENCE, AUDIENCE, CLIENT_ID, FixtureCredential, INITIAL_SECONDS as NOW, IssuerKey,
        PUBLIC_ORIGIN,
    },
    fixture_signin::{
        ALLOWED_WEB_ORIGIN, CLI_LINK_AUDIENCE, FixtureCentral, TestSignIn, TestTlsListener,
        WEB_LINK_AUDIENCE,
    },
};

#[tokio::test]
async fn lists_every_page_once_after_real_central_ends_authority() {
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(NOW, 0).unwrap(),
    ));
    let signing = Arc::new(IssuerKey::generate());
    let credential = FixtureCredential::new();
    let (signin_listener, certificate) =
        TestTlsListener::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let issuer = format!("https://{}", signin_listener.tcp.local_addr().unwrap());
    let cli_edge_listener = signin_listener.loopback_peer().await;
    let central_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let central_origin = format!("http://{}", central_listener.local_addr().unwrap());
    let root = tempfile::tempdir().unwrap();
    let host = Arc::new(
        TokioWorkspaceHost::open_with_signin(
            root.path(),
            clock.clone(),
            SignInTrustSettings {
                issuer: issuer.clone(),
                audience: AUDIENCE.to_owned(),
                admin_audience: ADMIN_AUDIENCE.to_owned(),
                web_link_audience: WEB_LINK_AUDIENCE.to_owned(),
                cli_link_audience: CLI_LINK_AUDIENCE.to_owned(),
                allowed_web_origin: ALLOWED_WEB_ORIGIN.to_owned(),
                machine_audience: "https://central.example.invalid/machine".to_owned(),
                public_origin: PUBLIC_ORIGIN.to_owned(),
                jwks_url: format!("{central_origin}/jwks"),
                service_id: Some(
                    "019f0000-0000-7000-8000-00000000d200"
                        .to_owned()
                        .try_into()
                        .unwrap(),
                ),
            },
        )
        .await
        .unwrap(),
    );
    let workspace_link = WorkspaceLink::new(host.clone());
    let keys = signing.jwks();
    let central_routes = workspace_link
        .router()
        .merge(organization_signin_router(host.clone()))
        .route("/jwks", get(move || async move { Json(keys) }));
    let stop = CancellationToken::new();
    let central_shutdown = stop.clone();
    let central = tokio::spawn(async move {
        axum::serve(central_listener, central_routes)
            .with_graceful_shutdown(central_shutdown.cancelled_owned())
            .await
            .unwrap();
    });

    let expected = seed_directory(&host, &central_origin, &issuer, &signing).await;
    let cli_edge_origin = format!("https://{}", cli_edge_listener.tcp.local_addr().unwrap());
    let signin = TestSignIn::new(
        clock.clone(),
        issuer.clone(),
        Some(FixtureCentral {
            public_origin: cli_edge_origin.clone(),
            upstream_origin: central_origin,
        }),
        signing,
        credential.clone(),
        PERSON,
    );
    let routes = signin.router();
    let cli_edge_routes = signin.central_router();
    let signin_shutdown = stop.clone();
    let cli_edge_shutdown = stop.clone();
    let front = tokio::spawn(async move {
        axum::serve(signin_listener, routes)
            .with_graceful_shutdown(signin_shutdown.cancelled_owned())
            .await
            .unwrap();
    });
    let cli_edge = tokio::spawn(async move {
        axum::serve(cli_edge_listener, cli_edge_routes)
            .with_graceful_shutdown(cli_edge_shutdown.cancelled_owned())
            .await
            .unwrap();
    });
    let target = FleetTarget::from_json(
        &serde_json::to_vec(&json!({
            "issuer":issuer, "organizationId":ORGANIZATION,
            "centralAdminAudience":ADMIN_AUDIENCE, "ownerFleetCliClientId":CLIENT_ID,
            "centralPublicOrigin":cli_edge_origin,
        }))
        .unwrap(),
    )
    .unwrap();
    let mut client =
        PersonLinkClient::with_trusted_root(target, credential, clock.clone(), certificate)
            .unwrap();

    signin.refuse_next_upgrade(reqwest::StatusCode::SERVICE_UNAVAILABLE);
    let first = client.list_workspaces().await.unwrap();
    assert_rows(&first, &expected);
    {
        let evidence = signin.evidence.lock().unwrap();
        assert_eq!((evidence.refreshes, evidence.upgrades), (1, 1));
        assert_eq!(evidence.mints, 2, "retry must mint a new single-use token");
        assert_eq!(
            evidence.recovery_mints, 1,
            "retry must signal the refused upgrade"
        );
        assert_eq!(evidence.refused_upgrades, [503]);
        assert!(evidence.closes.is_empty());
    }

    clock.advance(Duration::from_secs(301)).unwrap();
    let second = client.list_workspaces().await.unwrap();
    assert_rows(&second, &expected);
    assert!(signin.rotation_saved());
    {
        let evidence = signin.evidence.lock().unwrap();
        assert_eq!((evidence.refreshes, evidence.upgrades), (2, 2));
        assert_eq!(evidence.mints, 3);
        assert_eq!(evidence.recovery_mints, 1);
        assert_eq!(evidence.closes, [PersonLinkCloseCode::Reconnect.code()]);
        let [first_page, first_next, expired, replay, second_next] = evidence.reads.as_slice()
        else {
            assert_eq!(
                evidence.reads.len(),
                5,
                "two pages per listing and one retry"
            );
            return;
        };
        assert_eq!(
            [
                first_page.socket,
                first_next.socket,
                expired.socket,
                replay.socket,
                second_next.socket
            ],
            [1, 1, 1, 2, 2]
        );
        assert!(first_page.request.after.is_none());
        assert_eq!(
            first_next.request.after.as_ref(),
            Some(&first.get(99).unwrap().workspace.workspace_id)
        );
        assert_eq!(expired.request, replay.request);
        assert_ne!(expired.correlation, replay.correlation);
        assert_eq!(second_next.request.after, first_next.request.after);
        assert_eq!(
            second_next.request.operation_id,
            replay.request.operation_id
        );
        assert_ne!(first_page.request.operation_id, replay.request.operation_id);
    }
    drop(client);
    stop.cancel();
    workspace_link.begin_shutdown();
    front.await.unwrap();
    cli_edge.await.unwrap();
    signin.sockets.close();
    signin.sockets.wait().await;
    central.await.unwrap();
    workspace_link.shutdown().await;
    host.close().await;
}

#[tokio::test]
async fn creates_a_workspace_and_surfaces_refusals_on_real_central() {
    use central_person_link_client::workspaces::{
        CreateOrganizationWorkspaceRefusal, CreateOrganizationWorkspaceResult,
        WorkspaceCreateDescription, WorkspaceCreateName,
    };

    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(NOW, 0).unwrap(),
    ));
    let fixture = OwnerSignInOnCentral::start(clock).await;
    let signin = &fixture.signin;
    let mut client = signin.client();

    let name = WorkspaceCreateName::try_from("Engineering".to_owned()).unwrap();
    let description =
        WorkspaceCreateDescription::try_from("Core engineering workspace".to_owned()).unwrap();
    let created = client
        .create_workspace(name.clone(), description.clone())
        .await
        .unwrap();
    let CreateOrganizationWorkspaceResult::Created { workspace } = created else {
        panic!("expected workspace creation to succeed: {created:?}");
    };
    assert_eq!(workspace.name.as_str(), "Engineering");
    assert_eq!(workspace.description.as_str(), "Core engineering workspace");

    let listed = client.list_workspaces().await.unwrap();
    assert!(
        listed
            .iter()
            .any(|row| row.workspace.workspace_id == workspace.workspace_id)
    );

    let duplicate = client.create_workspace(name, description).await.unwrap();
    assert_eq!(
        duplicate,
        CreateOrganizationWorkspaceResult::Refused {
            reason: CreateOrganizationWorkspaceRefusal::NameInUse {},
        }
    );

    {
        let evidence = signin.relay.evidence.lock().unwrap();
        assert_eq!(evidence.workspace_creates.len(), 2);
        let first_op = &evidence.workspace_creates[0].request.operation_id;
        let second_op = &evidence.workspace_creates[1].request.operation_id;
        assert_ne!(first_op, second_op);
        assert_eq!(
            uuid::Uuid::parse_str(first_op.as_str())
                .unwrap()
                .get_version_num(),
            7
        );
    }

    drop(client);
    fixture.close().await;
}

/// The listed names are the expected ones, and the owner who created each
/// workspace is its manager.
fn assert_rows(
    rows: &[central_link_protocol::person_link_rpc::OrganizationWorkspaceListEntry],
    expected: &[String],
) {
    let mut actual: Vec<_> = rows.iter().map(|row| row.workspace.name.as_str()).collect();
    actual.sort_unstable();
    assert_eq!(actual, expected);
    assert!(rows.iter().all(|row| row.caller_membership
        == central_link_protocol::person_link_rpc::CallerWorkspaceMembership::ActiveManager));
}

async fn seed_directory(
    host: &TokioWorkspaceHost,
    central_origin: &str,
    issuer: &str,
    signing: &IssuerKey,
) -> Vec<String> {
    let organization = ORGANIZATION.to_owned().try_into().unwrap();
    let runtime = host.central(&organization).await.unwrap();
    let statement = signing.sign(
        "fleet-organization-stamp+jwt",
        &json!({
            "purpose":"fleet-organization-stamp", "version":1, "iss":issuer, "aud":AUDIENCE,
            "sub":ORGANIZATION, "organization_id":ORGANIZATION, "iat":NOW-60,"exp":NOW+86_400,
        }),
    );
    runtime
        .provision_organization(&ProvisionOrganization {
            organization_id: organization,
            organization_statement: statement.try_into().unwrap(),
        })
        .await
        .unwrap();
    for revision in [
        json!({"kind":"organization","organizationId":ORGANIZATION,"revision":3,"state":"active","permissionPolicyDigest":POLICY}),
        json!({"kind":"person","organizationId":ORGANIZATION,"personId":OWNER,"subjectId":OWNER_SUBJECT,"revision":4,"state":"active"}),
    ] {
        runtime
            .deliver_authorization_revision(&serde_json::from_value(revision).unwrap())
            .await
            .unwrap();
    }

    // The owner creates each workspace with a typed call on one person link.
    let bearer = signing.sign(
        "at+jwt",
        &json!({
            "iss":issuer, "aud":CLI_LINK_AUDIENCE, "sub":PERSON.person, "sid":PERSON.session,
            "iat":NOW - 1, "exp":NOW + 59,
            "jti":fresh_request_id(NOW).unwrap(), "token_profile":"person-ws-cli",
            "organization_id":ORGANIZATION, "authorization_subject_id":OWNER_SUBJECT,
            "person_revision":4, "organization_revision":3, "permission_policy_digest":POLICY,
            "permissions":["organization:view", "workspace:create"],
            "session_expires_at_ms":(NOW + 3_600) * 1000,
            "authorization_snapshot_at_ms":NOW * 1000,
            "authorization_snapshot_valid_until_ms":(NOW + 300) * 1000,
            "second_factor_at":NOW - 60, "second_factor_method":"totp",
        }),
    );
    let http = reqwest::Client::builder().no_proxy().build().unwrap();
    let mut socket = dial(
        &http,
        &format!("{central_origin}/v1/organizations/{ORGANIZATION}/ws/cli"),
        &bearer,
    )
    .await
    .unwrap();
    let mut names = Vec::new();
    for number in 0..101_u16 {
        let operation = fresh_request_id(NOW).unwrap();
        let name = format!("Workspace {number:03}");
        let answer = create_workspace_on_person_link(
            &mut socket,
            ORGANIZATION,
            &operation,
            &name,
            number + 1,
        )
        .await
        .unwrap();
        assert_eq!(
            serde_json::to_value(answer).unwrap().get("result"),
            Some(&json!("created")),
            "fixture workspace setup"
        );
        names.push(name);
    }
    names
}

#[tokio::test]
async fn gateway_mint_proves_its_own_post_and_replaces_rejected_access_once() {
    use router_clock::RuntimeClock;
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(NOW, 0).unwrap(),
    ));
    let (listener, root) = TestTlsListener::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let issuer = format!("https://{}", listener.tcp.local_addr().unwrap());
    let signin = TestSignIn::new(
        clock.clone(),
        issuer,
        Some(FixtureCentral {
            public_origin: "https://central.example".into(),
            upstream_origin: "https://central.example".into(),
        }),
        Arc::new(IssuerKey::generate()),
        FixtureCredential::new(),
        PERSON,
    );
    let routes = signin.router();
    let stop = CancellationToken::new();
    let shutdown = stop.clone();
    let task = tokio::spawn(async move {
        axum::serve(listener, routes)
            .with_graceful_shutdown(shutdown.cancelled_owned())
            .await
            .unwrap()
    });
    let client = signin.client(root);
    signin.reject_next_access_tokens(1);
    let machine = "019a3dce-2000-7000-8000-000000000088".parse().unwrap();
    let grant = client
        .mint_tui_gateway_upgrade(
            &machine,
            clock.monotonic_now().after(Duration::from_secs(2)),
        )
        .await
        .unwrap();
    assert_eq!(grant.target_machine_id.to_string(), machine.as_str());
    assert_eq!(grant.person_id.to_string(), PERSON.person);
    assert_eq!(grant.organization_id.to_string(), ORGANIZATION);
    {
        let evidence = signin.evidence.lock().unwrap();
        assert_eq!(
            (
                evidence.mints,
                evidence.rejected_mints,
                evidence.refreshes,
                evidence.recovery_mints
            ),
            (1, 1, 2, 0)
        );
    }
    stop.cancel();
    task.await.unwrap();
}
