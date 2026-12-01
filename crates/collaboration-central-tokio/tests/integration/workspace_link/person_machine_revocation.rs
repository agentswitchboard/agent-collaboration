//! A person revokes a machine's enrollment on the native person socket.

use super::fixture::{signed_clock, start_fixture};
use central_storage::{AlarmPublicationFailure, SqlValue, Statement};
use collaboration_central_conformance::{
    ConformanceResult,
    signin_fixtures::{
        OWNER,
        person_link::{
            PersonLinkFixture, REVOCATION_AUDIT, REVOCATION_READBACK, RevocationStored,
            RevokeCallCase, RevokeStoreFault, check_machine_revoke,
            check_machine_revoke_with_store_fault, check_revocation_audit,
            check_revocation_readback, revocation_allowance_seed,
        },
    },
};
use collaboration_central_tokio::test_support::{
    MACHINE_LINK_FIXTURE_MACHINE, start_production_link_fixture,
};

/// A call case, or a store fault armed under the production link dispatch.
#[derive(Clone, Copy)]
enum RevokeScenario {
    Call(RevokeCallCase),
    StoreFault(RevokeStoreFault),
}

impl RevokeScenario {
    const fn stored(self) -> RevocationStored {
        match self {
            Self::Call(case) => case.stored(),
            Self::StoreFault(fault) => fault.stored(),
        }
    }
}

async fn check_revoke(scenario: RevokeScenario) -> ConformanceResult<()> {
    let fixture = match scenario {
        RevokeScenario::Call(_) => start_fixture().await?,
        RevokeScenario::StoreFault(_) => start_production_link_fixture(signed_clock()?).await?,
    };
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
        let store = runtime.runtime().statement_host();
        if !matches!(
            store
                .run_batch(revocation_allowance_seed(MACHINE_LINK_FIXTURE_MACHINE))
                .await?,
            central_storage::BatchOutcome::Applied { .. }
        ) {
            return Err("the allowance seed was not applied".into());
        }
        let before = store.read(readback()).await?.rows;
        let private = reqwest::Client::builder()
            .no_proxy()
            .unix_socket(fixture.signin_socket.clone())
            .build()?;
        let post = async |path: &str, body: &serde_json::Value, headers: Vec<(&str, String)>| {
            let mut request = private
                .post(format!("http://central.local{path}"))
                .json(body);
            for (name, value) in headers {
                request = request.header(name, value);
            }
            let response = request.send().await?;
            Ok((response.status().as_u16(), response.bytes().await?.to_vec()))
        };
        let machine_url = fixture.url(fixture.organization_id.as_str());
        let person_url = format!(
            "{}/ws/web",
            machine_url
                .strip_suffix("/link")
                .ok_or("machine route fixture")?
        );
        let link = PersonLinkFixture {
            client: &client,
            person_url: &person_url,
            machine_url: &machine_url,
            organization: fixture.organization_id.as_str(),
            machine_token: &fixture.token,
        };
        let enrollment = fixture.enrollment_id.as_str();
        let operation = match scenario {
            RevokeScenario::Call(case) => {
                check_machine_revoke(link, enrollment, case, post).await?
            }
            RevokeScenario::StoreFault(fault) => {
                check_machine_revoke_with_store_fault(link, enrollment, fault, post, async || {
                    match fault {
                        RevokeStoreFault::PublicationFailsAfterCommit => store
                            .fail_next_alarm_publication(AlarmPublicationFailure::NoLaterGridMark),
                        RevokeStoreFault::ApprovalFailsBeforeCommit => {
                            store.fail_next_approval_after_write();
                        }
                    }
                    Ok(())
                })
                .await?
            }
        };
        let after = store.read(readback()).await?.rows;
        let audit = store
            .read(Statement {
                sql: REVOCATION_AUDIT,
                args: vec![SqlValue::Text(OWNER.to_owned())],
            })
            .await?
            .rows;
        check_revocation_readback(scenario.stored(), &before, &after)?;
        check_revocation_audit(
            scenario.stored(),
            &operation,
            enrollment,
            MACHINE_LINK_FIXTURE_MACHINE,
            &before,
            &audit,
        )?;
        let published = store.take_alarm_publication_failures();
        let expected_failures = match scenario {
            RevokeScenario::StoreFault(RevokeStoreFault::PublicationFailsAfterCommit) => {
                vec![AlarmPublicationFailure::NoLaterGridMark]
            }
            RevokeScenario::Call(_)
            | RevokeScenario::StoreFault(RevokeStoreFault::ApprovalFailsBeforeCommit) => vec![],
        };
        if published != expected_failures {
            return Err(format!(
                "the native alarm publisher reported {published:?}, expected {expected_failures:?}"
            )
            .into());
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    result
}

macro_rules! revoke_case {
    ($name:ident, $kind:ident($case:ident)) => {
        #[tokio::test]
        async fn $name() -> ConformanceResult<()> {
            check_revoke(RevokeScenario::$kind($kind::$case)).await
        }
    };
}

use RevokeCallCase as Call;
use RevokeStoreFault as StoreFault;

revoke_case!(
    native_person_revokes_and_the_machine_link_closes,
    Call(Revokes)
);
revoke_case!(
    native_person_revokes_with_a_factor_exactly_at_the_window,
    Call(RevokesAtFactorLimit)
);
revoke_case!(
    native_person_revoke_refuses_a_factor_past_the_window,
    Call(PastFactorLimit)
);
revoke_case!(
    native_person_revoke_needs_the_revoke_permission,
    Call(NoPermission)
);
revoke_case!(
    native_person_revoke_needs_a_recent_second_factor,
    Call(MissingFactor)
);
revoke_case!(
    native_person_revoke_of_an_unknown_enrollment_is_not_found,
    Call(UnknownEnrollment)
);
revoke_case!(
    native_person_revoke_for_another_organization_is_wrong_target,
    Call(OtherOrganization)
);
revoke_case!(
    native_committed_revoke_closes_the_machine_link_when_its_alarm_fails_to_publish,
    StoreFault(PublicationFailsAfterCommit)
);
revoke_case!(
    native_revoke_rolled_back_before_commit_answers_central_fault_and_keeps_the_machine,
    StoreFault(ApprovalFailsBeforeCommit)
);
