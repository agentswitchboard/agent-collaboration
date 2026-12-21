use super::super::machine_calls::revocation_outcome;
use super::*;
use crate::machines::{
    RevokeOrganizationMachineEnrollmentRefusal as MachineRefusal,
    RevokeOrganizationMachineEnrollmentResult as MachineAnswer,
};
use crate::{
    FleetTarget,
    connection_machine::ConnectionState,
    person_socket::PersonSocket,
    test_support::fixture_authority::{
        ADMIN_AUDIENCE, CLIENT_ID, FixtureCredential, INITIAL_SECONDS, PUBLIC_ORIGIN,
    },
};
use central_link_protocol::{
    DataFrame, FrameDirection, LinkCallRefusal, LinkFrame, TypedCallResult, encode_text,
};
use router_clock::ManualClock;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

fn operation() -> RequestId {
    "019f0000-0000-7000-8000-00000000c902".parse().unwrap()
}

#[tokio::test]
async fn older_central_refuses_each_engine_call_definitively_on_the_same_socket() {
    let target = FleetTarget::from_json(
        &serde_json::to_vec(&json!({
            "issuer": "https://issuer.example.invalid",
            "organizationId": "019f0000-0000-7000-8000-00000000c801",
            "centralAdminAudience": ADMIN_AUDIENCE,
            "ownerFleetCliClientId": CLIENT_ID,
            "centralPublicOrigin": PUBLIC_ORIGIN,
        }))
        .unwrap(),
    )
    .unwrap();
    let clock = Arc::new(ManualClock::new(
        chrono::DateTime::from_timestamp(INITIAL_SECONDS, 0).unwrap(),
    ));
    switchboard_outbound_tls::install_post_quantum_tls_provider().unwrap();
    let mut client = PersonLinkClient::new(target, FixtureCredential::new(), clock).unwrap();
    let calls = Arc::new(Mutex::new(Vec::new()));
    let observed = calls.clone();
    client.connection.get_mut().state = Some(ConnectionState::Connected(None));
    client.connection.get_mut().socket = Some(PersonSocket::FailedWrite {
        on_write: Box::new(move |text| {
            // A peer predating engineRepair can read the correlation without decoding the RPC.
            let frame: Value = serde_json::from_str(text).unwrap();
            assert_eq!(frame["kind"], "callCentral");
            assert_eq!(frame["request"]["call"], "engineRepair");
            observed
                .lock()
                .unwrap()
                .push(frame["request"]["envelope"]["body"]["operation"].clone());
            let reply = LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id: serde_json::from_value(frame["correlationId"].clone()).unwrap(),
                result: Box::new(TypedCallResult::Refused {
                    reason: LinkCallRefusal::UnknownCall,
                }),
            });
            VecDeque::from([encode_text(&reply, FrameDirection::ToRouter).unwrap()])
        }),
        replies: VecDeque::new(),
    });

    let attempt = "019f0000-0000-7000-8000-00000000c903".parse().unwrap();
    let refused = PersonLinkError::CallRefused(LinkCallRefusal::UnknownCall);
    assert_eq!(
        repair_outcome(
            operation(),
            Err(CallFailure::AfterFirstWrite(refused.clone()))
        ),
        Err(refused.clone())
    );
    assert_eq!(client.engine_health().await, Err(refused.clone()));
    assert_eq!(
        client.engine_retired(None, 1.try_into().unwrap()).await,
        Err(refused.clone())
    );
    assert_eq!(
        client.engine_retry(attempt, Some(operation())).await,
        Err(refused.clone())
    );
    assert_eq!(client.engine_discard(attempt, None).await, Err(refused));
    assert_eq!(
        *calls.lock().unwrap(),
        ["health", "listRetired", "retry", "discard"]
    );
    assert!(matches!(
        client.connection.get_mut().state,
        Some(ConnectionState::Connected(None))
    ));
}

#[test]
fn engine_repair_replays_keep_receipts_but_cannot_resolve_authority_refusals() {
    for progress in [WriteProgress::FirstAttempt, WriteProgress::Replay] {
        for reason in [
            Refusal::Conflict {},
            Refusal::NotFound {},
            Refusal::NotRetired {},
            Refusal::DiscardUnsupported {},
            Refusal::Stale {},
            Refusal::SubjectUnreadable {},
            Refusal::NotPermitted {},
            Refusal::SecondFactorRequired {
                within_seconds: 3600.try_into().unwrap(),
            },
        ] {
            let answer = Reply::Refused { reason };
            let outcome = repair_outcome(
                operation(),
                Ok(Answered {
                    reply: PersonReply::EngineRepair(answer.clone()),
                    write_progress: progress,
                }),
            );
            let authority = matches!(
                reason,
                Refusal::NotPermitted {} | Refusal::SecondFactorRequired { .. }
            );
            let expected = if authority && progress == WriteProgress::Replay {
                Err(PersonLinkError::EngineRepairAnswerLost {
                    operation_id: operation(),
                })
            } else {
                Ok(answer)
            };
            assert_eq!(outcome, expected);
        }
        for answer in [Reply::Retried {}, Reply::Discarded {}] {
            assert_eq!(
                repair_outcome(
                    operation(),
                    Ok(Answered {
                        reply: PersonReply::EngineRepair(answer.clone()),
                        write_progress: progress
                    })
                ),
                Ok(answer)
            );
        }
    }
}

#[test]
fn machine_removal_only_treats_replayed_refusals_as_unknown() {
    for progress in [WriteProgress::FirstAttempt, WriteProgress::Replay] {
        for answer in [
            MachineAnswer::Revoked {},
            MachineAnswer::AlreadyEnded {},
            MachineAnswer::NotFound {},
            MachineAnswer::Refused {
                reason: MachineRefusal::NotPermitted {},
            },
            MachineAnswer::Refused {
                reason: MachineRefusal::SecondFactorRequired {
                    within_seconds: 3600.try_into().unwrap(),
                },
            },
        ] {
            let result = revocation_outcome(
                operation(),
                Ok(Answered {
                    reply: PersonReply::MachineRevocation(answer),
                    write_progress: progress,
                }),
            );
            if progress == WriteProgress::Replay && matches!(answer, MachineAnswer::Refused { .. })
            {
                assert_eq!(
                    result,
                    Err(PersonLinkError::MachineRevocationAnswerLost {
                        operation_id: operation()
                    })
                );
            } else {
                assert_eq!(result, Ok(answer));
            }
        }
    }
}

#[test]
fn repair_and_removal_only_report_definitive_failures_before_write_or_on_first_refusal() {
    let refused = || PersonLinkError::CallRefused(LinkCallRefusal::CentralFault);
    for (failure, definitive) in [
        (
            CallFailure::BeforeWrite(PersonLinkError::Upgrade),
            Some(PersonLinkError::Upgrade),
        ),
        (
            CallFailure::BeforeWrite(PersonLinkError::CallEncoding),
            Some(PersonLinkError::Protocol),
        ),
        (CallFailure::AfterFirstWrite(refused()), Some(refused())),
        (
            CallFailure::AfterFirstWrite(PersonLinkError::Deadline),
            None,
        ),
        (CallFailure::AfterReplay(refused()), None),
        (CallFailure::AfterReplay(PersonLinkError::Socket), None),
    ] {
        let copy = match &failure {
            CallFailure::BeforeWrite(error) => CallFailure::BeforeWrite(error.clone()),
            CallFailure::AfterFirstWrite(error) => CallFailure::AfterFirstWrite(error.clone()),
            CallFailure::AfterReplay(error) => CallFailure::AfterReplay(error.clone()),
        };
        assert_eq!(
            repair_outcome(operation(), Err(failure)),
            Err(definitive
                .clone()
                .unwrap_or_else(|| PersonLinkError::EngineRepairAnswerLost {
                    operation_id: operation()
                }))
        );
        assert_eq!(
            revocation_outcome(operation(), Err(copy)),
            Err(
                definitive.unwrap_or_else(|| PersonLinkError::MachineRevocationAnswerLost {
                    operation_id: operation()
                })
            )
        );
    }
}
