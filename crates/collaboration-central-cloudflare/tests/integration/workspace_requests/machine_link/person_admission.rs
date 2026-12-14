use super::{Fixture, ORGANIZATION, fixture::open_sign_in};
use collaboration_central_conformance::{
    ConformanceResult,
    signin_fixtures::{
        ALLOWED_WEB_ORIGIN, NOW_SECONDS, Person, check_websocket_route_absent, machine_token,
        person_link::{
            CreateCallCase, LinkRoute, PersonLinkFixture, check_person_link_admission,
            check_workspace_create, check_workspace_list, client_link_bearer,
            organization_reads::{OrganizationReadCase, check_organization_read},
            person_link_bearer, upgrade_request,
        },
    },
};

#[tokio::test]
async fn workerd_person_upgrade_and_lifetime_rejects_machine_only_carrier() -> ConformanceResult<()>
{
    let fixture = Fixture::with_production_dispatcher_and_empty_directory().await?;
    let result = async {
        let machine_url = fixture.link_url(ORGANIZATION);
        let person_url = person_link_url(fixture.host.public_origin());
        check_person_link_admission(
            PersonLinkFixture {
                client: &fixture.client,
                person_url: &person_url,
                machine_url: &machine_url,
                organization: ORGANIZATION,
                machine_token: &fixture.token,
            },
            async |path, body, headers| {
                let mut request = fixture
                    .client
                    .post(format!("{}{path}", fixture.host.signin_origin()))
                    .json(body);
                for (name, value) in headers {
                    request = request.header(name, value);
                }
                let response = request.send().await?;
                Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
            },
            async |seconds| super::renewal::advance(&fixture, seconds).await,
        )
        .await?;
        check_empty_person_upgrade_response(&fixture.client, &person_url, None, 401).await
    }
    .await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn workerd_person_workspace_call_rejects_machine_only_carrier() -> ConformanceResult<()> {
    let fixture = Fixture::with_production_dispatcher_and_empty_directory().await?;
    let result = async {
        let machine_url = fixture.link_url(ORGANIZATION);
        let person_url = person_link_url(fixture.host.public_origin());
        check_workspace_list(
            PersonLinkFixture {
                client: &fixture.client,
                person_url: &person_url,
                machine_url: &machine_url,
                organization: ORGANIZATION,
                machine_token: &fixture.token,
            },
            async |path, body, headers| {
                let mut request = fixture
                    .client
                    .post(format!("{}{path}", fixture.host.signin_origin()))
                    .json(body);
                for (name, value) in headers {
                    request = request.header(name, value);
                }
                let response = request.send().await?;
                Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
            },
        )
        .await
    }
    .await;
    fixture.close().await?;
    result
}

async fn check_read_case(case: OrganizationReadCase) -> ConformanceResult<()> {
    let fixture = Fixture::with_production_dispatcher_and_empty_directory().await?;
    let result = async {
        let machine_url = fixture.link_url(ORGANIZATION);
        let person_url = person_link_url(fixture.host.public_origin());
        check_organization_read(
            PersonLinkFixture {
                client: &fixture.client,
                person_url: &person_url,
                machine_url: &machine_url,
                organization: ORGANIZATION,
                machine_token: &fixture.token,
            },
            async |path, body, headers| {
                let mut request = fixture
                    .client
                    .post(format!("{}{path}", fixture.host.signin_origin()))
                    .json(body);
                for (name, value) in headers {
                    request = request.header(name, value);
                }
                let response = request.send().await?;
                Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
            },
            case,
        )
        .await
    }
    .await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn workerd_person_lookup_rejects_signed_post_only_or_missing_as_fault_build()
-> ConformanceResult<()> {
    check_read_case(OrganizationReadCase::Lookup).await
}

#[tokio::test]
async fn workerd_person_audit_rejects_signed_post_only_or_inexact_cursor_build()
-> ConformanceResult<()> {
    check_read_case(OrganizationReadCase::AuditPages).await
}

#[tokio::test]
async fn workerd_person_reads_reject_shared_view_permission_build() -> ConformanceResult<()> {
    check_read_case(OrganizationReadCase::Permissions).await
}

#[tokio::test]
async fn workerd_person_reads_reject_machine_or_cross_organization_dispatch_build()
-> ConformanceResult<()> {
    check_read_case(OrganizationReadCase::PrincipalBoundaries).await
}

/// The retired `/person-link` answers 404 at the public front door, and the
/// private sign-in entry serves no WebSocket route at all.
#[tokio::test]
async fn workerd_person_link_and_private_websockets_404_rejects_leftover_upgrade_route()
-> ConformanceResult<()> {
    let fixture = Fixture::with_production_dispatcher_and_empty_directory().await?;
    let result = async {
        let public = fixture.host.public_origin().to_owned();
        let private = fixture.host.signin_origin();
        for (origin, route) in [
            (&public, "person-link"),
            (&private, "person-link"),
            (&private, "ws/web"),
            (&private, "ws/cli"),
            (&private, "link"),
        ] {
            check_websocket_route_absent(
                &fixture.client,
                &format!("{origin}/v1/organizations/{ORGANIZATION}/{route}"),
            )
            .await?;
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    result
}

#[tokio::test]
async fn workerd_missing_keys_on_person_upgrade_rejects_unconfigured_verifier_build()
-> ConformanceResult<()> {
    let (host, _, _plan_root) = open_sign_in(None, false, true).await?;
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .build()?;
    let person_url = person_link_url(host.public_origin());
    let person = Person::owner(ORGANIZATION, NOW_SECONDS)?;
    let bearer = person_link_bearer(&person, NOW_SECONDS, 100, 140)?;

    // C2: configured trust without its key binding fails closed at the front
    // door, before it judges the credential, so even a missing bearer is 503.
    check_empty_person_upgrade_response(&client, &person_url, None, 503).await?;
    let upgrade =
        check_empty_person_upgrade_response(&client, &person_url, Some(&bearer), 503).await;
    host.assert_jwks_requests(0).await?;
    host.close().await;
    upgrade
}

/// C2: a Worker with no sign-in configuration wakes no object on any route.
#[tokio::test]
async fn workerd_front_door_without_sign_in_trust_is_unavailable_on_every_route()
-> ConformanceResult<()> {
    let clock = std::sync::Arc::new(router_clock::ManualClock::starting_at(
        runtime_primitives::SyncTime::from_unix_millis(NOW_SECONDS * 1000),
    )?);
    let host = super::super::workerd_host::WorkerdHost::open_without_sign_in(clock).await?;
    let client = crate::workspace_requests::support::http_client_builder()
        .no_proxy()
        .build()?;
    let person = Person::owner(ORGANIZATION, NOW_SECONDS)?;
    let result = async {
        for (route, token) in [
            (
                "ws/web",
                person_link_bearer(&person, NOW_SECONDS, 100, 140)?,
            ),
            (
                "ws/cli",
                client_link_bearer(&person, LinkRoute::Cli, NOW_SECONDS, 100, 140)?,
            ),
            (
                "link",
                machine_token(
                    ORGANIZATION,
                    super::fixture::MACHINE_ID,
                    "019f0000-0000-7000-8000-00000000cf05",
                    NOW_SECONDS,
                    NOW_SECONDS + 300,
                )?,
            ),
        ] {
            let url = format!(
                "{}/v1/organizations/{ORGANIZATION}/{route}",
                host.public_origin()
            );
            let response = upgrade_request(&client, &url, &token)?.send().await?;
            let status = response.status().as_u16();
            if status != 503 || !response.bytes().await?.is_empty() {
                return Err(format!("{route}: expected an empty 503, got {status}").into());
            }
        }
        let calls: u64 = client
            .get(format!(
                "{}/test-support/front-door/object-calls/{ORGANIZATION}",
                host.public_origin()
            ))
            .send()
            .await?
            .json()
            .await?;
        if calls != 0 {
            return Err(format!("the front door made {calls} object calls").into());
        }
        Ok(())
    }
    .await;
    host.close().await;
    result
}

pub(super) fn person_link_url(origin: &str) -> String {
    format!("{origin}/v1/organizations/{ORGANIZATION}/ws/web")
}

async fn check_empty_person_upgrade_response(
    client: &reqwest::Client,
    url: &str,
    bearer: Option<&str>,
    expected: u16,
) -> ConformanceResult<()> {
    let request = match bearer {
        Some(token) => upgrade_request(client, url, token)?,
        // The web app's Origin with no bearer entry: refused as a missing credential.
        None => client
            .get(url)
            .header("origin", ALLOWED_WEB_ORIGIN)
            .header("connection", "Upgrade")
            .header("upgrade", "websocket")
            .header("sec-websocket-version", "13")
            .header("sec-websocket-key", "dGhlIHNhbXBsZSBub25jZQ=="),
    };
    let response = request.send().await?;
    if response.status().as_u16() != expected {
        return Err(format!(
            "person upgrade expected HTTP {expected}, got {}",
            response.status()
        )
        .into());
    }
    if !response.bytes().await?.is_empty() {
        return Err(format!("person upgrade expected an empty HTTP {expected} response").into());
    }
    Ok(())
}

async fn check_create(case: CreateCallCase) -> ConformanceResult<()> {
    let fixture = Fixture::with_production_dispatcher_and_empty_directory().await?;
    let result = async {
        let machine_url = fixture.link_url(ORGANIZATION);
        let person_url = person_link_url(fixture.host.public_origin());
        check_workspace_create(
            PersonLinkFixture {
                client: &fixture.client,
                person_url: &person_url,
                machine_url: &machine_url,
                organization: ORGANIZATION,
                machine_token: &fixture.token,
            },
            case,
            async |path, body, headers| {
                let mut request = fixture
                    .client
                    .post(format!("{}{path}", fixture.host.signin_origin()))
                    .json(body);
                for (name, value) in headers {
                    request = request.header(name, value);
                }
                let response = request.send().await?;
                Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
            },
            async |elapsed| super::renewal::advance_time(&fixture, elapsed).await,
        )
        .await
    }
    .await;
    fixture.close().await?;
    result
}

macro_rules! create_case {
    ($name:ident, $case:ident) => {
        #[tokio::test]
        async fn $name() -> ConformanceResult<()> {
            check_create(CreateCallCase::$case).await
        }
    };
}

create_case!(
    workerd_person_create_rejects_exclusive_factor_start,
    AtFactorTime
);
create_case!(
    workerd_person_create_accepts_twenty_minute_factor,
    AtTwentyMinutes
);
create_case!(
    workerd_person_create_rejects_exclusive_factor_end,
    AtFactorLimit
);
create_case!(
    workerd_person_create_rejects_shortened_stale_factor_window,
    PastFactorLimit
);
create_case!(
    workerd_person_create_rejects_shortened_missing_factor_window,
    MissingFactor
);
create_case!(
    workerd_person_create_rejects_shortened_future_factor_window,
    FutureFactor
);
create_case!(
    workerd_person_create_rejects_permission_conflict_projection,
    NoPermission
);
create_case!(
    workerd_person_create_rejects_name_collision_permission_projection,
    DuplicateName
);
create_case!(
    workerd_person_create_rejects_changed_operation_name_projection,
    ChangedOperation
);
create_case!(
    workerd_person_create_replay_serves_the_retained_answer,
    RetainedReplay
);
