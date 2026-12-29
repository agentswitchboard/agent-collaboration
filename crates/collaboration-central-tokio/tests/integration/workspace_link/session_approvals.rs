//! Session approvals (`initiative/D119`, P1) on the real Tokio link and its
//! organization store: the shared conformance scenarios, with the Mac owner's
//! decisions made through the runtime's own Person entry point and time moved
//! only on the fixture's one injected clock.
use super::fixture::signed_clock;
use super::typed_calls::connect;
use central_link_protocol::{DataFrame, LinkFrame, SessionAdmissionApprovedTarget};
use collaboration_central_conformance::{
    ConformanceResult as Result,
    session_approval_scenarios::{
        OwnerFloorRevision, SessionApprovalPeople, check_session_admission,
        check_session_admission_crash_recovery, check_session_admission_push,
        check_session_approval_revision_pins, check_session_approvals_are_not_join_requests,
        check_session_full_access,
    },
    signin_fixtures as signed,
};
use collaboration_central_tokio::test_support::{
    MACHINE_LINK_FIXTURE_MACHINE, MachineLinkFixture, start_session_link_fixture,
};
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use serde_json::json;

/// Another Mac the fixture owner enrolls.
const OTHER_MACHINE: &str = "019f0000-0000-7000-8000-00000000d1f0";

/// A second Mac the same owner enrolled, allowed in the session workspace,
/// connected and welcomed on its own link.
async fn other_machine_socket(fixture: &MachineLinkFixture) -> Result<WebSocket> {
    let (_, bearer) = fixture
        .grant_machine(OTHER_MACHINE, "019f0000-0000-7000-8000-00000000d1f1")
        .await?;
    fixture.allow_session_workspace(OTHER_MACHINE).await?;
    welcomed_socket(fixture, &bearer).await
}

/// A link presenting `bearer`, once Central has welcomed it.
async fn welcomed_socket(fixture: &MachineLinkFixture, bearer: &str) -> Result<WebSocket> {
    let mut socket = fixture
        .client()?
        .get(fixture.url(fixture.organization_id.as_str()))
        .bearer_auth(bearer)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    if !matches!(
        super::fixture::receive(&mut socket).await?,
        LinkFrame::Data(DataFrame::Welcome { .. })
    ) {
        return Err("the machine link was not welcomed".into());
    }
    Ok(socket)
}

/// The organization floor and the owner's and member's active person floors.
async fn floors(fixture: &MachineLinkFixture) -> Result<()> {
    let runtime = fixture.host.central(&fixture.organization_id).await?;
    for floor in [
        json!({"kind":"organization", "organizationId":signed::ORGANIZATION, "revision":3,
            "state":"active", "permissionPolicyDigest":signed::POLICY}),
        json!({"kind":"person", "organizationId":signed::ORGANIZATION, "personId":signed::OWNER,
            "subjectId":signed::OWNER_SUBJECT, "revision":4, "state":"active"}),
        json!({"kind":"person", "organizationId":signed::ORGANIZATION, "personId":signed::MEMBER,
            "subjectId":signed::MEMBER_SUBJECT, "revision":2, "state":"active"}),
    ] {
        runtime
            .deliver_authorization_revision(&serde_json::from_value(floor)?)
            .await?;
    }
    Ok(())
}

/// The owner's organization or person floor at a later, still active revision.
fn later_floor(revision: OwnerFloorRevision) -> serde_json::Value {
    match revision {
        OwnerFloorRevision::Organization(revision) => json!({"kind":"organization",
            "organizationId":signed::ORGANIZATION, "revision":revision, "state":"active",
            "permissionPolicyDigest":signed::POLICY}),
        OwnerFloorRevision::Owner(revision) => json!({"kind":"person",
            "organizationId":signed::ORGANIZATION, "personId":signed::OWNER,
            "subjectId":signed::OWNER_SUBJECT, "revision":revision, "state":"active"}),
    }
}

fn people() -> Result<SessionApprovalPeople> {
    Ok(SessionApprovalPeople {
        owner: signed::OWNER.parse()?,
        member: signed::MEMBER.parse()?,
    })
}

#[tokio::test]
async fn tokio_session_admission_push_requires_commit_and_a_capable_link() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        floors(&fixture).await?;
        let target = SessionAdmissionApprovedTarget {
            organization_id: fixture.organization_id.clone(),
            machine_id: MACHINE_LINK_FIXTURE_MACHINE.parse()?,
            enrollment_id: fixture.enrollment_id.clone(),
        };
        let owner = signed::OWNER.parse()?;
        let central = fixture.host.central(&fixture.organization_id).await?;
        let store = central.runtime().statement_host();
        check_session_admission_push(
            &target,
            &owner,
            async || connect(&fixture).await,
            async |batch| store.run_batch(batch).await,
            async |op| {
                let caller = central.governance_caller(&owner, Vec::new(), true).await?;
                Ok(central.execute_person_session_approval(&caller, op).await?)
            },
            async |operation_id| {
                store.inject_engine_commit_fault(fleet_runtime::EngineCommitFault {
                    key: collaboration_central_core::engine_probe::InstanceKey(
                        operation_id.to_string(),
                    ),
                    kind: fleet_runtime::EngineCommitFaultKind::Unavailable,
                });
                Ok(())
            },
        )
        .await?;
        let target = central_link_protocol::MachineChangeNoticeTarget {
            organization_id: target.organization_id,
            machine_id: target.machine_id,
            enrollment_id: target.enrollment_id,
        };
        for version in [5_u16, 6] {
            let mut peer = fixture
                .client()?
                .get(fixture.url(fixture.organization_id.as_str()))
                .bearer_auth(&fixture.token)
                .header(
                    central_link_protocol::MAC_VOCABULARY_HEADER,
                    version.to_string(),
                )
                .upgrade()
                .send()
                .await?
                .into_websocket()
                .await?;
            collaboration_central_conformance::session_approval_scenarios::check_change_approval(
                &mut peer,
                &target,
                version,
                async |op| {
                    let caller = central.governance_caller(&owner, Vec::new(), true).await?;
                    Ok(central.execute_person_session_approval(&caller, op).await?)
                },
            )
            .await?;
            if version == 6 {
                let request = fleet_rpc::Envelope {
                    target: target.clone(),
                    body: central_link_protocol::MachineChangeNoticeRequest {
                        topic: central_link_protocol::MachineChangeTopic::KeepWarmPolicy {
                            workspace_id: None,
                            session_id: None,
                        },
                    },
                };
                let result = fixture
                    .host
                    .call_machine::<central_link_protocol::MachineChangeNoticeRpc>(
                        &target.organization_id,
                        &target.machine_id,
                        request,
                    )
                    .await;
                if !matches!(result, Err(fleet_rpc::CallFailure::NeverReached)) {
                    return Err("raw machine call accepted a service-owned change".into());
                }
                collaboration_central_conformance::approval_link_scenarios::heartbeat(&mut peer)
                    .await?;
            }
            peer.close(reqwest_websocket::CloseCode::Normal, None)
                .await?;
        }
        Ok(())
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_session_admission_needs_the_mac_owner_and_is_used_once() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        floors(&fixture).await?;
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let runtime = owner.runtime();
        let store = runtime.statement_host();
        check_session_admission(
            &mut socket,
            &fixture.organization_id,
            &people()?,
            async |statement| store.read(statement).await,
            async |batch| store.run_batch(batch).await,
            async |person, fresh, op| {
                let caller = owner.governance_caller(person, Vec::new(), fresh).await?;
                Ok(owner.execute_person_session_approval(&caller, op).await?)
            },
            async |step| {
                fixture
                    .clock
                    .advance(step)
                    .map_err(|error| format!("{error:?}"))?;
                Ok(())
            },
        )
        .await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_session_full_access_is_used_once_for_its_exact_target() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        floors(&fixture).await?;
        let mut socket = connect(&fixture).await?;
        let mut other_socket = other_machine_socket(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let runtime = owner.runtime();
        let store = runtime.statement_host();
        check_session_full_access(
            &mut socket,
            &mut other_socket,
            &fixture.organization_id,
            &people()?,
            async |batch| store.run_batch(batch).await,
            async |person, fresh, op| {
                let caller = owner.governance_caller(person, Vec::new(), fresh).await?;
                Ok(owner.execute_person_session_approval(&caller, op).await?)
            },
            async |step| {
                fixture
                    .clock
                    .advance(step)
                    .map_err(|error| format!("{error:?}"))?;
                Ok(())
            },
            async || welcomed_socket(&fixture, &fixture.mint_machine_token().await?).await,
        )
        .await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_join_request_calls_never_reach_a_session_approval() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        floors(&fixture).await?;
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let runtime = owner.runtime();
        let store = runtime.statement_host();
        check_session_approvals_are_not_join_requests(
            &mut socket,
            &fixture.organization_id,
            &people()?,
            async |batch| store.run_batch(batch).await,
            async |person, op| {
                // The Ask-to-Join permissions, so each call reaches its lookup.
                let permissions = vec![
                    fleet_signin::FleetPermission::ViewOrganization,
                    fleet_signin::FleetPermission::DiscoverWorkspaces,
                ];
                let caller = owner.governance_caller(person, permissions, true).await?;
                Ok(owner.execute_workspace_join_request(&caller, op).await?)
            },
        )
        .await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_session_approval_recovers_an_unsaved_admission_once() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        floors(&fixture).await?;
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let runtime = owner.runtime();
        let store = runtime.statement_host();
        check_session_admission_crash_recovery(
            &mut socket,
            &fixture.organization_id,
            &people()?,
            async |batch| store.run_batch(batch).await,
            async |person, fresh, op| {
                let caller = owner.governance_caller(person, Vec::new(), fresh).await?;
                Ok(owner.execute_person_session_approval(&caller, op).await?)
            },
        )
        .await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_session_approvals_fail_closed_when_a_pinned_signin_revision_moves() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        floors(&fixture).await?;
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let runtime = owner.runtime();
        let store = runtime.statement_host();
        check_session_approval_revision_pins(
            &mut socket,
            &fixture.organization_id,
            &people()?,
            async |batch| store.run_batch(batch).await,
            async |person, fresh, op| {
                let caller = owner.governance_caller(person, Vec::new(), fresh).await?;
                Ok(owner.execute_person_session_approval(&caller, op).await?)
            },
            async |revision| {
                owner
                    .deliver_authorization_revision(&serde_json::from_value(later_floor(revision))?)
                    .await?;
                Ok(())
            },
        )
        .await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn tokio_d136_authority_and_complete_machine_directory() -> Result<()> {
    let fixture = start_session_link_fixture(signed_clock()?).await?;
    let observed = async {
        floors(&fixture).await?;
        let mut socket = connect(&fixture).await?;
        let owner = fixture.host.central(&fixture.organization_id).await?;
        let store = owner.runtime().statement_host();
        collaboration_central_conformance::router_managed_auto_join::check_auto_join(
            &mut socket,
            &fixture.organization_id,
            collaboration_central_tokio::test_support::MACHINE_LINK_FIXTURE_MACHINE,
            async |statement| store.read(statement).await,
            async |batch| store.run_batch(batch).await,
        )
        .await
    }
    .await;
    fixture.close().await?;
    observed
}
