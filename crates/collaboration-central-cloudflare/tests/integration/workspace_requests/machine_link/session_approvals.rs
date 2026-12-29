//! Session approvals (`initiative/D119`, P1) on the real workerd link and its
//! Durable Object store: the same conformance scenarios the Tokio host runs,
//! with the Mac owner's decisions made through the object's own Person entry
//! point and time moved only on the fixture's one injected clock.
use super::fixture::{ConnectedLink, Fixture, MACHINE_ID, approve_machine, grant, receive};
use central_link_protocol::person_link_rpc::{PersonSessionApprovalOp, PersonSessionApprovalReply};
use central_link_protocol::{DataFrame, SessionAdmissionApprovedTarget};
use central_storage::BatchOutcome;
use collaboration_central_conformance::session_link_scenarios::session_workspace_allowance_batch;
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
use fleet_contracts::MachineTokenDecision;
use reqwest_websocket::{RequestBuilderExt, WebSocket};
use router_clock::RuntimeClock;
use serde_json::{Value, json};
use workspace_ids::PersonId;

/// Another Mac the fixture owner enrolls.
const OTHER_MACHINE: &str = "019f0000-0000-7000-8000-00000000d1f0";

/// A second Mac the same owner enrolled, allowed in the session workspace,
/// connected and welcomed on its own link.
async fn other_machine_socket(fixture: &Fixture) -> Result<WebSocket> {
    let now = fixture.clock.utc_now().timestamp();
    let enrollment = approve_machine(
        &fixture.host,
        &fixture.client,
        OTHER_MACHINE,
        "019f0000-0000-7000-8000-00000000d1f1",
        now,
    )
    .await?;
    let MachineTokenDecision::Grant {
        decided_at,
        grant_expires_at,
        ..
    } = grant(&fixture.host, &fixture.client, &enrollment).await?
    else {
        return Err("workerd refused the second machine's grant".into());
    };
    let allowed = fixture
        .runtime()
        .run_batch(session_workspace_allowance_batch(OTHER_MACHINE))
        .await?;
    if !matches!(allowed, BatchOutcome::Applied { .. }) {
        return Err("the second machine was not allowed the session workspace".into());
    }
    let bearer = signed::machine_token(
        fixture.organization.as_str(),
        OTHER_MACHINE,
        enrollment.as_str(),
        decided_at.0,
        grant_expires_at.0,
    )?;
    welcomed_socket(fixture, &bearer).await
}

/// The fixture Mac's own link again, under a token granted at the object's now.
async fn regranted_socket(fixture: &Fixture) -> Result<WebSocket> {
    sync_clock(fixture).await?;
    let MachineTokenDecision::Grant {
        decided_at,
        grant_expires_at,
        ..
    } = grant(&fixture.host, &fixture.client, &fixture.enrollment).await?
    else {
        return Err("workerd refused the fixture machine's new grant".into());
    };
    let bearer = signed::machine_token(
        fixture.organization.as_str(),
        MACHINE_ID,
        fixture.enrollment.as_str(),
        decided_at.0,
        grant_expires_at.0,
    )?;
    welcomed_socket(fixture, &bearer).await
}

/// A link presenting `bearer`, once the object has welcomed it.
async fn welcomed_socket(fixture: &Fixture, bearer: &str) -> Result<WebSocket> {
    let mut socket = fixture
        .client
        .get(fixture.link_url(fixture.organization.as_str()))
        .bearer_auth(bearer)
        .upgrade()
        .send()
        .await?
        .into_websocket()
        .await?;
    if !matches!(receive(&mut socket).await?, DataFrame::Welcome { .. }) {
        return Err("the machine link was not welcomed".into());
    }
    Ok(socket)
}

/// Tell the object the fixture clock's now before a call it should see.
async fn sync_clock(fixture: &Fixture) -> Result<()> {
    let now = fixture.clock.utc_now().timestamp_millis();
    if !fixture.runtime().control::<bool>("clock", &now).await? {
        return Err("the object refused the fixture clock".into());
    }
    Ok(())
}

async fn governance(fixture: &Fixture, call: Value) -> Result<Value> {
    sync_clock(fixture).await?;
    let answer: Value = fixture
        .runtime()
        .control("raw-workspace-governance", &(&fixture.organization, call))
        .await?;
    match answer["kind"].as_str() {
        Some("answered") => Ok(answer["reply"].clone()),
        _ => Err(format!("governance fixture refused the call: {answer}").into()),
    }
}

/// The organization floor and the owner's and member's active person floors.
async fn floors(fixture: &Fixture) -> Result<()> {
    let organization = fixture.organization.as_str();
    for revision in [
        json!({"kind":"organization", "organizationId":organization, "revision":3,
            "state":"active", "permissionPolicyDigest":signed::POLICY}),
        json!({"kind":"person", "organizationId":organization, "personId":signed::OWNER,
            "subjectId":signed::OWNER_SUBJECT, "revision":4, "state":"active"}),
        json!({"kind":"person", "organizationId":organization, "personId":signed::MEMBER,
            "subjectId":signed::MEMBER_SUBJECT, "revision":2, "state":"active"}),
    ] {
        governance(fixture, json!({"kind":"floor", "revision":revision})).await?;
    }
    Ok(())
}

/// The owner's organization or person floor at a later, still active revision.
async fn later_floor(fixture: &Fixture, revision: OwnerFloorRevision) -> Result<()> {
    let organization = fixture.organization.as_str();
    let floor = match revision {
        OwnerFloorRevision::Organization(revision) => json!({"kind":"organization",
            "organizationId":organization, "revision":revision, "state":"active",
            "permissionPolicyDigest":signed::POLICY}),
        OwnerFloorRevision::Owner(revision) => json!({"kind":"person",
            "organizationId":organization, "personId":signed::OWNER,
            "subjectId":signed::OWNER_SUBJECT, "revision":revision, "state":"active"}),
    };
    governance(fixture, json!({"kind":"floor", "revision":floor})).await?;
    Ok(())
}

async fn person_call(
    fixture: &Fixture,
    person: &PersonId,
    fresh: bool,
    op: PersonSessionApprovalOp,
) -> Result<PersonSessionApprovalReply> {
    let caller = json!({"person": person, "permissions": [], "secondFactorFresh": fresh});
    let reply = governance(
        fixture,
        json!({"kind":"sessionApproval", "caller":caller, "op":op}),
    )
    .await?;
    Ok(serde_json::from_value(reply)?)
}

fn people() -> Result<SessionApprovalPeople> {
    Ok(SessionApprovalPeople {
        owner: signed::OWNER.parse()?,
        member: signed::MEMBER.parse()?,
    })
}

#[tokio::test]
async fn workerd_session_admission_push_requires_commit_and_a_capable_link() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        floors(&fixture).await?;
        let target = SessionAdmissionApprovedTarget {
            organization_id: fixture.organization.clone(),
            machine_id: MACHINE_ID.parse()?,
            enrollment_id: fixture.enrollment.clone(),
        };
        let owner = signed::OWNER.parse()?;
        let store = fixture.runtime();
        check_session_admission_push(
            &target,
            &owner,
            async || welcomed_socket(&fixture, &fixture.token).await,
            async |batch| store.run_batch(batch).await,
            async |op| person_call(&fixture, &owner, true, op).await,
            async |operation_id| {
                store
                    .inject_engine_commit_fault(fleet_runtime::EngineCommitFault {
                        key: collaboration_central_core::engine_probe::InstanceKey(
                            operation_id.to_string(),
                        ),
                        kind: fleet_runtime::EngineCommitFaultKind::Unavailable,
                    })
                    .await;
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
                .client
                .get(fixture.link_url(fixture.organization.as_str()))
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
                    if version == 6 {
                        fixture.host.c2_evict(&fixture.organization).await?;
                    }
                    let caller = json!({"person":owner,"permissions":[],"secondFactorFresh":true});
                    let call = json!({"kind":"sessionApproval","caller":caller,"op":op});
                    let answer: Value = store
                        .control("raw-workspace-governance", &(&fixture.organization, call))
                        .await?;
                    if answer["kind"] != "answered" {
                        return Err("approval was not answered after eviction".into());
                    }
                    Ok(serde_json::from_value(answer["reply"].clone())?)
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
                let response = super::super::workerd_host::workerd_control_http_client()
                    .post(format!(
                        "{}/test-support/workspace/{}/typed-change-production-ingress",
                        fixture.host.public_origin(),
                        fixture.organization.as_str()
                    ))
                    .json(&request)
                    .send()
                    .await?;
                if response.status() != reqwest::StatusCode::CONFLICT
                    || response.json::<Value>().await? != json!({"kind":"neverReached"})
                {
                    return Err("internal ingress accepted a service-owned change".into());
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
async fn workerd_session_admission_needs_the_mac_owner_and_is_used_once() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        floors(&fixture).await?;
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        check_session_admission(
            &mut link.socket,
            &fixture.organization,
            &people()?,
            async |statement| store.read(statement).await,
            async |batch| store.run_batch(batch).await,
            async |person, fresh, op| person_call(&fixture, person, fresh, op).await,
            async |step| {
                fixture
                    .clock
                    .advance(step)
                    .map_err(|error| format!("{error:?}"))?;
                sync_clock(&fixture).await
            },
        )
        .await?;
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_session_full_access_is_used_once_for_its_exact_target() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        floors(&fixture).await?;
        let mut link = ConnectedLink::open(&fixture).await?;
        let mut other_socket = other_machine_socket(&fixture).await?;
        let store = fixture.runtime();
        check_session_full_access(
            &mut link.socket,
            &mut other_socket,
            &fixture.organization,
            &people()?,
            async |batch| store.run_batch(batch).await,
            async |person, fresh, op| person_call(&fixture, person, fresh, op).await,
            async |step| {
                fixture
                    .clock
                    .advance(step)
                    .map_err(|error| format!("{error:?}"))?;
                sync_clock(&fixture).await
            },
            async || regranted_socket(&fixture).await,
        )
        .await?;
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_join_request_calls_never_reach_a_session_approval() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        floors(&fixture).await?;
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        check_session_approvals_are_not_join_requests(
            &mut link.socket,
            &fixture.organization,
            &people()?,
            async |batch| store.run_batch(batch).await,
            async |person, op| {
                // The Ask-to-Join permissions, so each call reaches its lookup.
                let permissions = [
                    fleet_signin::FleetPermission::ViewOrganization,
                    fleet_signin::FleetPermission::DiscoverWorkspaces,
                ];
                let caller =
                    json!({"person": person, "permissions": permissions, "secondFactorFresh": true});
                let reply = governance(
                    &fixture,
                    json!({"kind":"joinRequest", "caller":caller, "op":op}),
                )
                .await?;
                Ok(serde_json::from_value(reply)?)
            },
        )
        .await?;
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_session_approval_recovers_an_unsaved_admission_once() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        floors(&fixture).await?;
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        check_session_admission_crash_recovery(
            &mut link.socket,
            &fixture.organization,
            &people()?,
            async |batch| store.run_batch(batch).await,
            async |person, fresh, op| person_call(&fixture, person, fresh, op).await,
        )
        .await?;
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_session_approvals_fail_closed_when_a_pinned_signin_revision_moves() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        floors(&fixture).await?;
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        check_session_approval_revision_pins(
            &mut link.socket,
            &fixture.organization,
            &people()?,
            async |batch| store.run_batch(batch).await,
            async |person, fresh, op| person_call(&fixture, person, fresh, op).await,
            async |revision| later_floor(&fixture, revision).await,
        )
        .await?;
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}

#[tokio::test]
async fn workerd_d136_authority_and_complete_machine_directory() -> Result<()> {
    let fixture = Fixture::with_production_dispatcher().await?;
    let observed = async {
        floors(&fixture).await?;
        let mut link = ConnectedLink::open(&fixture).await?;
        let store = fixture.runtime();
        collaboration_central_conformance::router_managed_auto_join::check_auto_join(
            &mut link.socket,
            &fixture.organization,
            MACHINE_ID,
            async |statement| store.read(statement).await,
            async |batch| store.run_batch(batch).await,
        )
        .await?;
        link.close().await
    }
    .await;
    fixture.close().await?;
    observed
}
