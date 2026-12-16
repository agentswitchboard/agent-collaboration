use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use central_link_protocol::{
    CentralCall, CentralLinkRpc, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame,
    TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        WorkspaceMembershipRefusal, WorkspaceMembershipReply, WorkspaceMembershipRequest,
        WorkspaceMembershipRpc,
    },
};
use fleet_rpc::Envelope;
use router_clock::ManualClock;
use serde_json::json;
use workspace_ids::{PersonId, RequestId, WorkspaceId};

use super::*;
use crate::{
    FleetTarget,
    connection_machine::ConnectionState,
    person_socket::PersonSocket,
    test_support::fixture_authority::{
        ADMIN_AUDIENCE, CLIENT_ID, FixtureCredential, INITIAL_SECONDS, PUBLIC_ORIGIN,
    },
};

const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000e201";
const PERSON: &str = "019f0000-0000-7000-8000-00000000e202";
const OPERATION: &str = "019f0000-0000-7000-8000-00000000e230";

fn remove_member() -> (RequestId, WorkspaceMembershipRequest) {
    let operation_id: RequestId = OPERATION.parse().unwrap();
    let request = WorkspaceMembershipRequest::RemoveMember {
        operation_id: operation_id.clone(),
        workspace_id: WORKSPACE.parse().unwrap(),
        target_person_id: PERSON.parse().unwrap(),
    };
    (operation_id, request)
}

fn connected_client(
    on_write: impl FnMut(&str) -> VecDeque<String> + Send + 'static,
) -> PersonLinkClient {
    let target = FleetTarget::from_json(
        &serde_json::to_vec(&json!({
            "issuer":"https://issuer.example.invalid",
            "organizationId":"019f0000-0000-7000-8000-00000000e200",
            "centralAdminAudience":ADMIN_AUDIENCE,
            "ownerFleetCliClientId":CLIENT_ID,
            "centralPublicOrigin":PUBLIC_ORIGIN,
        }))
        .unwrap(),
    )
    .unwrap();
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
    ));
    // The Person Link client needs the TLS provider every process entry installs first.
    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
    let mut client = PersonLinkClient::new(target, FixtureCredential::new(), clock).unwrap();
    client.connection.get_mut().state = Some(ConnectionState::Connected(None));
    client.connection.get_mut().socket = Some(PersonSocket::FailedWrite {
        on_write: Box::new(on_write),
        replies: VecDeque::new(),
    });
    client
}

/// Answers every membership call with `reply`, recording each request Central sees.
fn answering(
    reply: WorkspaceMembershipReply,
    seen: Arc<Mutex<Vec<WorkspaceMembershipRequest>>>,
) -> impl FnMut(&str) -> VecDeque<String> + Send + 'static {
    move |text| {
        let LinkFrame::Data(DataFrame::CallCentral {
            correlation_id,
            request,
        }) = decode_text(text, FrameDirection::ToCentral).unwrap()
        else {
            return VecDeque::new();
        };
        let CentralCall::WorkspaceMembership(envelope) = *request else {
            return VecDeque::new();
        };
        seen.lock().unwrap().push(envelope.body);
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered {
                reply: WorkspaceMembershipRpc::reply(Envelope {
                    target: envelope.target,
                    body: Box::new(reply.clone()),
                }),
            }),
        });
        VecDeque::from([encode_text(&frame, FrameDirection::ToRouter).unwrap()])
    }
}

#[tokio::test]
async fn a_membership_write_travels_as_the_workspace_membership_call_and_returns_its_reply() {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let removed = WorkspaceMembershipReply::Removed {
        workspace_id: WORKSPACE.parse::<WorkspaceId>().unwrap(),
        person_id: PERSON.parse::<PersonId>().unwrap(),
    };
    let mut client = connected_client(answering(removed.clone(), seen.clone()));
    let (_operation_id, request) = remove_member();

    let outcome = client.workspace_membership(request.clone()).await.unwrap();

    assert_eq!(outcome, WorkspaceMembershipOutcome::Reply(removed));
    assert_eq!(*seen.lock().unwrap(), vec![request]);
}

#[tokio::test]
async fn a_first_attempt_refusal_from_central_is_its_answer() {
    let refused = WorkspaceMembershipReply::Refused {
        reason: WorkspaceMembershipRefusal::NotMember {},
    };
    let mut client = connected_client(answering(refused.clone(), Arc::default()));
    let (_operation_id, request) = remove_member();

    let outcome = client.workspace_membership(request).await.unwrap();

    assert_eq!(outcome, WorkspaceMembershipOutcome::Reply(refused));
}

#[tokio::test]
async fn an_unanswered_write_is_possibly_applied_under_its_operation_id() {
    let mut client = connected_client(|_| VecDeque::new());
    let (operation_id, request) = remove_member();

    let outcome = client.workspace_membership(request).await.unwrap();

    assert!(matches!(
        outcome,
        WorkspaceMembershipOutcome::PossiblyApplied { operation_id: observed, .. }
            if observed == operation_id
    ));
}

#[test]
fn a_live_authority_refusal_of_a_replay_does_not_answer_the_first_attempt() {
    let operation_id: RequestId = OPERATION.parse().unwrap();
    for reason in [
        WorkspaceMembershipRefusal::NotPermitted {},
        WorkspaceMembershipRefusal::NotMember {},
        WorkspaceMembershipRefusal::NotWorkspaceManager {},
    ] {
        let outcome = membership_write_outcome(
            operation_id.clone(),
            Ok(Answered {
                reply: PersonReply::WorkspaceMembership(Box::new(
                    WorkspaceMembershipReply::Refused {
                        reason: reason.clone(),
                    },
                )),
                write_progress: WriteProgress::Replay,
            }),
        )
        .unwrap();
        assert_eq!(
            outcome,
            WorkspaceMembershipOutcome::PossiblyApplied {
                operation_id: operation_id.clone(),
                cause: PersonLinkError::ReplayRefused(LinkCallRefusal::NotPermitted),
            },
            "{reason:?} on a replay"
        );
    }
    // A record-specific refusal of the replay is Central's retained answer.
    let conflict = WorkspaceMembershipReply::Refused {
        reason: WorkspaceMembershipRefusal::OperationConflict {},
    };
    let outcome = membership_write_outcome(
        operation_id,
        Ok(Answered {
            reply: PersonReply::WorkspaceMembership(Box::new(conflict.clone())),
            write_progress: WriteProgress::Replay,
        }),
    )
    .unwrap();
    assert_eq!(outcome, WorkspaceMembershipOutcome::Reply(conflict));
}

#[test]
fn a_link_refusal_of_a_replay_is_possibly_applied() {
    let operation_id: RequestId = OPERATION.parse().unwrap();
    let outcome = membership_write_outcome(
        operation_id.clone(),
        Err(CallFailure::AfterReplay(PersonLinkError::CallRefused(
            LinkCallRefusal::NotPermitted,
        ))),
    )
    .unwrap();
    assert_eq!(
        outcome,
        WorkspaceMembershipOutcome::PossiblyApplied {
            operation_id,
            cause: PersonLinkError::ReplayRefused(LinkCallRefusal::NotPermitted),
        }
    );
}
