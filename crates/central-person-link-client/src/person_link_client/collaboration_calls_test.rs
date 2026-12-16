use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use central_link_protocol::{
    CentralCall, CentralLinkRpc, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame,
    TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        CollaborationPageLimit, WorkspaceCollaborationAnswer, WorkspaceCollaborationOperation,
        WorkspaceCollaborationRefusal, WorkspaceCollaborationResult, WorkspaceCollaborationRpc,
    },
};
use fleet_rpc::Envelope;
use router_clock::ManualClock;
use serde_json::json;
use workspace_ids::{RequestId, WorkspaceId};

use super::*;
use crate::{
    FleetTarget,
    connection_machine::ConnectionState,
    person_socket::PersonSocket,
    test_support::fixture_authority::{
        ADMIN_AUDIENCE, CLIENT_ID, FixtureCredential, INITIAL_SECONDS, PUBLIC_ORIGIN,
    },
};

const WS_A: &str = "019f0000-0000-7000-8000-00000000d101";
const WS_B: &str = "019f0000-0000-7000-8000-00000000d102";
const REQ: &str = "019f0000-0000-7000-8000-00000000d130";

fn propose_op() -> (RequestId, WorkspaceCollaborationOperation) {
    let request_id: RequestId = REQ.parse().unwrap();
    let op = WorkspaceCollaborationOperation::Propose {
        request_id: request_id.clone(),
        proposing_workspace_id: WS_A.parse().unwrap(),
        peer_workspace_id: WS_B.parse().unwrap(),
    };
    (request_id, op)
}

fn connected_client(
    on_write: impl FnMut(&str) -> VecDeque<String> + Send + 'static,
) -> PersonLinkClient {
    let target = FleetTarget::from_json(
        &serde_json::to_vec(&json!({
            "issuer":"https://issuer.example.invalid",
            "organizationId":"019f0000-0000-7000-8000-00000000d100",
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

#[tokio::test]
async fn unanswered_collaboration_write_returns_possibly_applied_with_original_request_id() {
    let written = Arc::new(Mutex::new(0_usize));
    let written_cb = written.clone();
    let mut client = connected_client(move |text| {
        let LinkFrame::Data(DataFrame::CallCentral { request, .. }) =
            decode_text(text, FrameDirection::ToCentral).unwrap()
        else {
            return VecDeque::new();
        };
        if matches!(*request, CentralCall::WorkspaceCollaboration(_)) {
            *written_cb.lock().unwrap() += 1;
        }
        VecDeque::new()
    });
    let (request_id, op) = propose_op();

    let outcome = client.workspace_collaboration(op).await.unwrap();

    assert!(*written.lock().unwrap() >= 1);
    assert!(matches!(
        outcome,
        WorkspaceCollaborationOutcome::PossiblyApplied {
            request_id: observed,
            ..
        } if observed == request_id
    ));
}

#[tokio::test]
async fn first_attempt_refusal_returns_refused_without_possibly_applied() {
    let mut client = connected_client(|text| {
        let LinkFrame::Data(DataFrame::CallCentral { correlation_id, .. }) =
            decode_text(text, FrameDirection::ToCentral).unwrap()
        else {
            return VecDeque::new();
        };
        VecDeque::from([encode_text(
            &LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result: Box::new(TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                }),
            }),
            FrameDirection::ToRouter,
        )
        .unwrap()])
    });
    let (_request_id, op) = propose_op();

    let outcome = client.workspace_collaboration(op).await.unwrap();
    assert_eq!(
        outcome,
        WorkspaceCollaborationOutcome::Refused {
            reason: LinkCallRefusal::NotPermitted,
        }
    );
}

#[test]
fn replay_not_permitted_preserves_possibly_applied_and_original_request_id() {
    let request_id: RequestId = REQ.parse().unwrap();

    let after_replay = collaboration_mutation_outcome(
        request_id.clone(),
        Err(CallFailure::AfterReplay(PersonLinkError::CallRefused(
            LinkCallRefusal::NotPermitted,
        ))),
    )
    .unwrap();
    assert_eq!(
        after_replay,
        WorkspaceCollaborationOutcome::PossiblyApplied {
            request_id: request_id.clone(),
            cause: PersonLinkError::ReplayRefused(LinkCallRefusal::NotPermitted),
        }
    );

    let replay_authority_denied = collaboration_mutation_outcome(
        request_id.clone(),
        Ok(Answered {
            reply: PersonReply::WorkspaceCollaboration(Box::new(
                WorkspaceCollaborationResult::Refused {
                    refusal: WorkspaceCollaborationRefusal::WorkspaceAuthorityDenied {
                        workspace_id: WS_A.parse().unwrap(),
                    },
                },
            )),
            write_progress: WriteProgress::Replay,
        }),
    )
    .unwrap();
    assert_eq!(
        replay_authority_denied,
        WorkspaceCollaborationOutcome::PossiblyApplied {
            request_id: request_id.clone(),
            cause: PersonLinkError::ReplayRefused(LinkCallRefusal::NotPermitted),
        }
    );

    let before_write = collaboration_mutation_outcome(
        request_id,
        Err(CallFailure::BeforeWrite(PersonLinkError::Deadline)),
    );
    assert_eq!(before_write, Err(PersonLinkError::Deadline));
}

#[tokio::test]
async fn read_only_list_operation_returns_reply_or_read_error_normally() {
    let mut client = connected_client(|text| {
        let LinkFrame::Data(DataFrame::CallCentral {
            correlation_id,
            request,
        }) = decode_text(text, FrameDirection::ToCentral).unwrap()
        else {
            return VecDeque::new();
        };
        let CentralCall::WorkspaceCollaboration(request) = *request else {
            return VecDeque::new();
        };
        let reply = WorkspaceCollaborationRpc::reply(Envelope {
            target: request.target,
            body: Box::new(WorkspaceCollaborationResult::Done {
                answer: WorkspaceCollaborationAnswer::Listed {
                    limit: CollaborationPageLimit::new(10).unwrap(),
                    after_collaboration_id: None,
                    collaborations: Vec::new(),
                    next_after_collaboration_id: None,
                },
            }),
        });
        VecDeque::from([encode_text(
            &LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result: Box::new(TypedCallResult::Answered { reply }),
            }),
            FrameDirection::ToRouter,
        )
        .unwrap()])
    });

    let outcome = client
        .workspace_collaboration(WorkspaceCollaborationOperation::List {
            workspace_id: WS_A.parse::<WorkspaceId>().unwrap(),
            state: None,
            limit: CollaborationPageLimit::new(10).unwrap(),
            after_collaboration_id: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        WorkspaceCollaborationOutcome::Reply(WorkspaceCollaborationResult::Done {
            answer: WorkspaceCollaborationAnswer::Listed { .. }
        })
    ));
}
