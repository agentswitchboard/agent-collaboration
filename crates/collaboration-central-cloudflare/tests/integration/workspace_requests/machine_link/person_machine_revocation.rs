//! A person revokes a machine's enrollment on the Worker person socket.

use super::{Fixture, ORGANIZATION, person_admission::person_link_url};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::{
    ConformanceResult,
    signin_fixtures::{
        OWNER,
        person_link::{
            PersonLinkFixture, REVOCATION_READBACK, RevokeCallCase, check_machine_revoke,
            check_revocation_readback,
        },
    },
};

async fn check_revoke(case: RevokeCallCase) -> ConformanceResult<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let readback = || Statement {
        sql: REVOCATION_READBACK,
        args: vec![
            SqlValue::Text(OWNER.to_owned()),
            SqlValue::Text(fixture.enrollment.as_str().to_owned()),
        ],
    };
    let result = async {
        let before = fixture.runtime().read(readback()).await?.rows;
        let machine_url = fixture.link_url(ORGANIZATION);
        let person_url = person_link_url(fixture.host.public_origin());
        check_machine_revoke(
            PersonLinkFixture {
                client: &fixture.client,
                person_url: &person_url,
                machine_url: &machine_url,
                organization: ORGANIZATION,
                machine_token: &fixture.token,
            },
            fixture.enrollment.as_str(),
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
        )
        .await?;
        let after = fixture.runtime().read(readback()).await?.rows;
        check_revocation_readback(case, &before, &after)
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

revoke_case!(workerd_person_revokes_and_the_machine_link_closes, Revokes);
revoke_case!(
    workerd_person_revokes_with_a_factor_exactly_at_the_window,
    RevokesAtFactorLimit
);
revoke_case!(
    workerd_person_revoke_refuses_a_factor_past_the_window,
    PastFactorLimit
);
revoke_case!(
    workerd_person_revoke_needs_the_revoke_permission,
    NoPermission
);
revoke_case!(
    workerd_person_revoke_needs_a_recent_second_factor,
    MissingFactor
);
revoke_case!(
    workerd_person_revoke_of_an_unknown_enrollment_is_not_found,
    UnknownEnrollment
);
revoke_case!(
    workerd_person_revoke_for_another_organization_is_wrong_target,
    OtherOrganization
);
