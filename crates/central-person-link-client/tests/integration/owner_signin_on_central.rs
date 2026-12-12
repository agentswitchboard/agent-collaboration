//! A real Tokio Central with the owner's organization and person published,
//! fronted by the TLS Sign-in relay whose CLI-token route mints that Central's
//! person bearer. Shared by journeys that need a person call to complete.

use std::sync::Arc;

use central_person_link_client::test_support::fixture_signin::ApprovalSignIn;
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person,
    person_link::{LinkRoute, client_link_bearer},
};
use collaboration_central_tokio::test_support::{MachineLinkFixture, start_session_link_fixture};
use router_clock::ManualClock;
use serde_json::json;

use super::PERSON;

pub(crate) struct OwnerSignInOnCentral {
    pub(crate) central: MachineLinkFixture,
    pub(crate) signin: ApprovalSignIn,
}

impl OwnerSignInOnCentral {
    pub(crate) async fn start(clock: Arc<ManualClock>) -> Self {
        let central = start_session_link_fixture(clock.clone()).await.unwrap();
        let runtime = central
            .host
            .central(&central.organization_id)
            .await
            .unwrap();
        for floor in [
            json!({"kind":"organization", "organizationId":ORGANIZATION, "revision":3,
                "state":"active", "permissionPolicyDigest":POLICY}),
            json!({"kind":"person", "organizationId":ORGANIZATION, "personId":OWNER,
                "subjectId":OWNER_SUBJECT, "revision":4, "state":"active"}),
        ] {
            runtime
                .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
                .await
                .unwrap();
        }
        let signin = ApprovalSignIn::start(clock, central.origin(), PERSON, move |now, _| {
            let mut person = Person::owner(ORGANIZATION, now).unwrap();
            person.second_factor_at = Some(now - 30);
            client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
        })
        .await;
        Self { central, signin }
    }

    pub(crate) async fn close(self) {
        self.signin.close().await;
        self.central.close().await.unwrap();
    }
}
