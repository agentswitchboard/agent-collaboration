//! An allowance change whose answer is lost to a reconnect, replayed against
//! a real Central: a typed refusal of the replay never reads as "nothing
//! changed", because the first attempt may have committed.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use central_link_protocol::PersonLinkCloseCode;
use central_person_link_client::{
    PersonLinkError,
    machines::{MachineAllowanceState, SetMachineWorkspaceAllowanceResult},
    test_support::{
        fixture_authority::INITIAL_SECONDS,
        fixture_signin::{ApprovalRelayFault, ApprovalSignIn},
    },
    workspaces::{
        CreateOrganizationWorkspaceResult, WorkspaceCreateDescription, WorkspaceCreateName,
    },
};
use central_storage::{SqlValue, Statement};
use collaboration_central_conformance::signin_fixtures::{
    ORGANIZATION, OWNER, OWNER_SUBJECT, POLICY, Person,
    person_link::{LinkRoute, client_link_bearer},
};
use collaboration_central_tokio::test_support::{
    MACHINE_LINK_FIXTURE_MACHINE, MachineLinkFixture, start_production_link_fixture,
};
use router_clock::ManualClock;
use serde_json::json;

use super::PERSON;

const ALLOW: &str = "workspaceAdmin:allowMachine";

/// Central with its enrolled machine, which starts with no workspaces, and a
/// sign-in whose bearer may allow machines on the first socket and, on later
/// sockets, only when `replay_may_allow` is set.
async fn start(replay_may_allow: bool) -> (MachineLinkFixture, ApprovalSignIn) {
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
    let replay_may_allow = Arc::new(AtomicBool::new(replay_may_allow));
    let signin = ApprovalSignIn::start(clock, central.origin(), PERSON, move |now, socket| {
        let mut person = Person::owner(ORGANIZATION, now).unwrap();
        person.second_factor_at = Some(now - 30);
        if socket == 1 || replay_may_allow.load(Ordering::SeqCst) {
            person.permissions.push(ALLOW.to_owned());
        }
        client_link_bearer(&person, LinkRoute::Cli, now, 300, 600).unwrap()
    })
    .await;
    (central, signin)
}

async fn stored_pairs(central: &MachineLinkFixture) -> Vec<Vec<SqlValue>> {
    central
        .host
        .central(&central.organization_id)
        .await
        .unwrap()
        .runtime()
        .statement_host()
        .read(Statement {
            sql: "SELECT machine_id, workspace_id, state FROM login_machine_allowances",
            args: vec![],
        })
        .await
        .unwrap()
        .rows
}

/// Allows the fixture machine into a new workspace while the relay drops
/// Central's committed answer and closes the socket for reconnect.
async fn allow_with_lost_answer(
    replay_may_allow: bool,
) -> (
    Result<SetMachineWorkspaceAllowanceResult, PersonLinkError>,
    Vec<Vec<SqlValue>>,
    String,
) {
    let (central, signin) = start(replay_may_allow).await;
    let mut client = signin.client();
    let created = client
        .create_workspace(
            WorkspaceCreateName::try_from("Replayed allowance".to_owned()).unwrap(),
            WorkspaceCreateDescription::try_from(String::new()).unwrap(),
        )
        .await
        .unwrap();
    let workspace = match created {
        CreateOrganizationWorkspaceResult::Created { workspace } => Some(workspace),
        CreateOrganizationWorkspaceResult::Refused { .. } => None,
    }
    .unwrap();
    signin
        .relay
        .script_once(ApprovalRelayFault::CloseForReconnectAfterAllowanceOnSocket { socket: 1 });

    let outcome = client
        .set_machine_workspace_allowance(
            MACHINE_LINK_FIXTURE_MACHINE.parse().unwrap(),
            workspace.workspace_id.clone(),
            MachineAllowanceState::Active,
        )
        .await;

    let pairs = stored_pairs(&central).await;
    {
        let evidence = signin.relay.evidence.lock().unwrap();
        // The first attempt and exactly one replay.
        let [first, replay]: &[_; 2] = evidence.allowance_calls.as_slice().try_into().unwrap();
        assert_eq!((first.socket, replay.socket), (1, 2));
        assert_eq!(
            first.request, replay.request,
            "the replay reuses the operation id"
        );
        assert_ne!(first.correlation, replay.correlation);
        assert_eq!(evidence.closes, [PersonLinkCloseCode::Reconnect.code()]);
    }
    drop(client);
    signin.close().await;
    central.close().await.unwrap();
    (outcome, pairs, workspace.workspace_id.to_string())
}

#[tokio::test]
async fn a_refused_replay_after_a_committed_first_attempt_is_reported_as_possibly_applied() {
    // Act: the replay's bearer no longer carries the allow permission.
    let (outcome, pairs, workspace) = allow_with_lost_answer(false).await;

    // Assert: the first attempt committed, and the client does not call the
    // replay's refusal an answer to it.
    assert_eq!(outcome, Err(PersonLinkError::AllowanceAnswerLost));
    assert_eq!(
        pairs,
        [vec![
            SqlValue::Text(MACHINE_LINK_FIXTURE_MACHINE.to_owned()),
            SqlValue::Text(workspace),
            SqlValue::Text("active".to_owned()),
        ]]
    );
}

#[tokio::test]
async fn a_permitted_replay_answers_the_committed_first_attempt() {
    // Act
    let (outcome, pairs, workspace) = allow_with_lost_answer(true).await;

    // Assert: Central answers the replay from the operation's receipt.
    let Ok(SetMachineWorkspaceAllowanceResult::Applied { allowance }) = outcome else {
        panic!("expected the first attempt's answer, got {outcome:?}");
    };
    assert_eq!(allowance.workspace_id.to_string(), workspace);
    assert_eq!(allowance.state, MachineAllowanceState::Active);
    assert_eq!(pairs.len(), 1);
}
