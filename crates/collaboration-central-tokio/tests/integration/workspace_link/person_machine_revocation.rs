//! A person revokes a machine's enrollment on the native person socket.

use super::fixture::start_fixture;
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
    ConformanceResult,
    signin_fixtures::{
        OWNER,
        person_link::{
            PersonLinkFixture, REVOCATION_AUDIT, REVOCATION_READBACK, RevokeCallCase,
            check_machine_revoke, check_revocation_audit, check_revocation_readback,
            revocation_allowance_seed,
        },
    },
};

async fn check_revoke(case: RevokeCallCase) -> ConformanceResult<()> {
    let fixture = start_fixture().await?;
    let readback = || Statement {
        sql: REVOCATION_READBACK,
        args: vec![
            SqlValue::Text(OWNER.to_owned()),
            SqlValue::Text(fixture.enrollment_id.as_str().to_owned()),
        ],
    };
    let result = async {
        let client = fixture.client()?;
        let runtime = fixture.host.central(&fixture.organization_id).await?;
        if !matches!(
            runtime
                .runtime()
                .statement_host()
                .run_batch(revocation_allowance_seed(
                    collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE,
                ))
                .await?,
            central_storage::BatchOutcome::Applied { .. }
        ) {
            return Err("the allowance seed was not applied".into());
        }
        let before = runtime
            .runtime()
            .statement_host()
            .read(readback())
            .await?
            .rows;
        let private = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(fixture.signin_socket.clone())
            .build()?;
        let machine_url = fixture.url(fixture.organization_id.as_str());
        let person_url = format!(
            "{}/person-link",
            machine_url
                .strip_suffix("/link")
                .ok_or("machine route fixture")?
        );
        let operation = check_machine_revoke(
            PersonLinkFixture {
                client: &client,
                person_url: &person_url,
                machine_url: &machine_url,
                organization: fixture.organization_id.as_str(),
                machine_token: &fixture.token,
            },
            fixture.enrollment_id.as_str(),
            case,
            async |path, body, headers| {
                let mut request = private
                    .post(format!("http://central.local{path}"))
                    .json(body);
                for (name, value) in headers {
                    request = request.header(name, value);
                }
                let response = request.send().await?;
                Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
            },
        )
        .await?;
        let after = runtime
            .runtime()
            .statement_host()
            .read(readback())
            .await?
            .rows;
        let audit = runtime
            .runtime()
            .statement_host()
            .read(Statement {
                sql: REVOCATION_AUDIT,
                args: vec![SqlValue::Text(OWNER.to_owned())],
            })
            .await?
            .rows;
        check_revocation_readback(case, &before, &after)?;
        check_revocation_audit(
            case,
            &operation,
            fixture.enrollment_id.as_str(),
            collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE,
            &before,
            &audit,
        )
    }
    .await;
    fixture.close().await?;
    result
}

macro_rules! revoke_case {
    ($name:ident, $case:ident) => {
        #[tokio::test]
        async fn $name() -> ConformanceResult<()> {
            check_revoke(RevokeCallCase::$case).await
        }
    };
}

revoke_case!(native_person_revokes_and_the_machine_link_closes, Revokes);
revoke_case!(
    native_person_revokes_with_a_factor_exactly_at_the_window,
    RevokesAtFactorLimit
);
revoke_case!(
    native_person_revoke_refuses_a_factor_past_the_window,
    PastFactorLimit
);
revoke_case!(
    native_person_revoke_needs_the_revoke_permission,
    NoPermission
);
revoke_case!(
    native_person_revoke_needs_a_recent_second_factor,
    MissingFactor
);
revoke_case!(
    native_person_revoke_of_an_unknown_enrollment_is_not_found,
    UnknownEnrollment
);
revoke_case!(
    native_person_revoke_for_another_organization_is_wrong_target,
    OtherOrganization
);
