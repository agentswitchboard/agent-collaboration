use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

use central_link_protocol::{
    CentralCall, CentralLinkRpc, DataFrame, FrameDirection, LinkCallRefusal, LinkFrame,
    TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        BotHarnessSubmission, CollaborationPageLimit, WorkspaceBotAnswer, WorkspaceBotOperation,
        WorkspaceBotResult, WorkspaceBotRpc,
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

const WS_A: &str = "019f0000-0000-7000-8000-00000000e101";
const REQ: &str = "019f0000-0000-7000-8000-00000000e130";

fn register_op() -> (RequestId, WorkspaceBotOperation) {
    let request_id: RequestId = REQ.parse().unwrap();
    let op = WorkspaceBotOperation::RegisterBot {
        request_id: request_id.clone(),
        home_workspaces: vec![WS_A.parse().unwrap()],
        display_name: "Ops Bot".to_owned().try_into().unwrap(),
        harness_kind: BotHarnessSubmission::PiDurable,
    };
    (request_id, op)
}

fn connected_client(
    on_write: impl FnMut(&str) -> VecDeque<String> + Send + 'static,
) -> PersonLinkClient {
    let target = FleetTarget::from_json(
        &serde_json::to_vec(&json!({
            "issuer":"https://issuer.example.invalid",
            "organizationId":"019f0000-0000-7000-8000-00000000e100",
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
async fn unanswered_bot_write_returns_possibly_applied_with_original_request_id() {
    let written = Arc::new(Mutex::new(0_usize));
    let written_cb = written.clone();
    let mut client = connected_client(move |text| {
        let LinkFrame::Data(DataFrame::CallCentral { request, .. }) =
            decode_text(text, FrameDirection::ToCentral).unwrap()
        else {
            return VecDeque::new();
        };
        if matches!(*request, CentralCall::WorkspaceBot(_)) {
            *written_cb.lock().unwrap() += 1;
        }
        VecDeque::new()
    });
    let (request_id, op) = register_op();

    let outcome = client.workspace_bot(op).await.unwrap();

    assert!(*written.lock().unwrap() >= 1);
    assert!(matches!(
        outcome,
        WorkspaceBotOutcome::PossiblyApplied {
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
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            }),
        });
        VecDeque::from([encode_text(&frame, FrameDirection::ToRouter).unwrap()])
    });
    let (_request_id, op) = register_op();

    let outcome = client.workspace_bot(op).await.unwrap();
    assert_eq!(
        outcome,
        WorkspaceBotOutcome::Refused {
            reason: LinkCallRefusal::NotPermitted,
        }
    );
}

#[tokio::test]
async fn bot_read_returns_reply_cleanly() {
    let mut client = connected_client(|text| {
        let LinkFrame::Data(DataFrame::CallCentral {
            correlation_id,
            request,
        }) = decode_text(text, FrameDirection::ToCentral).unwrap()
        else {
            return VecDeque::new();
        };
        let CentralCall::WorkspaceBot(envelope) = *request else {
            return VecDeque::new();
        };
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Answered {
                reply: WorkspaceBotRpc::reply(Envelope {
                    target: envelope.target,
                    body: Box::new(WorkspaceBotResult::Done {
                        answer: WorkspaceBotAnswer::BotsListed {
                            limit: CollaborationPageLimit::default(),
                            after_bot_id: None,
                            bots: Vec::new(),
                            next_after_bot_id: None,
                        },
                    }),
                }),
            }),
        });
        VecDeque::from([encode_text(&frame, FrameDirection::ToRouter).unwrap()])
    });

    let outcome = client
        .workspace_bot(WorkspaceBotOperation::ListBots {
            workspace_id: Some(WS_A.parse::<WorkspaceId>().unwrap()),
            state: None,
            limit: CollaborationPageLimit::default(),
            after_bot_id: None,
        })
        .await
        .unwrap();
    assert!(matches!(
        outcome,
        WorkspaceBotOutcome::Reply(WorkspaceBotResult::Done {
            answer: WorkspaceBotAnswer::BotsListed { .. }
        })
    ));
}

#[test]
fn replay_refusal_maps_to_possibly_applied() {
    let request_id: RequestId = REQ.parse().unwrap();
    let outcome = bot_mutation_outcome(
        request_id.clone(),
        Err(CallFailure::AfterReplay(PersonLinkError::CallRefused(
            LinkCallRefusal::NotPermitted,
        ))),
    )
    .unwrap();
    assert_eq!(
        outcome,
        WorkspaceBotOutcome::PossiblyApplied {
            request_id,
            cause: PersonLinkError::ReplayRefused(LinkCallRefusal::NotPermitted),
        }
    );
}
