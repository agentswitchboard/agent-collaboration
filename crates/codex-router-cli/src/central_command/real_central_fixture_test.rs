//! A real Tokio Central and fixture Sign-in for the person-link command tests.
use std::sync::Arc;

use central_person_link_client::{
    PersonLinkClient,
    test_support::{
        fixture_authority::{FixturePerson, INITIAL_SECONDS},
        fixture_signin::ApprovalSignIn,
    },
};
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person, SESSION,
    person_link::{LinkRoute, client_link_bearer},
};
use collaboration_central_tokio::test_support::{
    MachineLinkFixture, start_production_link_fixture,
};
use router_clock::ManualClock;
use serde_json::json;

const PERSON: FixturePerson = FixturePerson {
    organization: ORGANIZATION,
    person: OWNER,
    subject: OWNER_SUBJECT,
    policy: POLICY,
    session: SESSION,
};

/// Central with one enrolled machine and the owner's floors, reached through a
/// Sign-in that mints the owner's CLI bearer as `configure` shapes it. The
/// machine starts with no workspaces: these tests own the directory.
pub(super) struct RealCentralFixture {
    central: MachineLinkFixture,
    pub(super) signin: ApprovalSignIn,
    pub(super) clock: Arc<ManualClock>,
}

impl RealCentralFixture {
    pub(super) async fn start(configure: impl Fn(&mut Person) + Send + Sync + 'static) -> Self {
        let clock = Arc::new(ManualClock::new(
            chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
        ));
        let central = start_production_link_fixture(clock.clone()).await.unwrap();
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
        let signin =
            ApprovalSignIn::start(clock.clone(), central.origin(), PERSON, move |now, _| {
                let mut person = Person::owner(ORGANIZATION, now).unwrap();
                person.second_factor_at = Some(now - 30);
                configure(&mut person);
                client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
            })
            .await;
        Self {
            central,
            signin,
            clock,
        }
    }

    /// Publishes another person's active floor so they can be added to a workspace.
    pub(super) async fn activate_person(&self, person: &str, subject: &str) {
        let runtime = self
            .central
            .host
            .central(&self.central.organization_id)
            .await
            .unwrap();
        let floor = json!({"kind":"person", "organizationId":ORGANIZATION, "personId":person,
            "subjectId":subject, "revision":1, "state":"active"});
        runtime
            .deliver_authorization_revision(&serde_json::from_value(floor).unwrap())
            .await
            .unwrap();
    }

    pub(super) fn client(&self) -> PersonLinkClient {
        self.signin.client()
    }

    pub(super) fn script_relay_fault(
        &self,
        fault: central_person_link_client::test_support::fixture_signin::ApprovalRelayFault,
    ) {
        self.signin.relay.script_once(fault);
    }

    pub(super) async fn close(self) {
        self.signin.close().await;
        self.central.close().await.unwrap();
    }
}
