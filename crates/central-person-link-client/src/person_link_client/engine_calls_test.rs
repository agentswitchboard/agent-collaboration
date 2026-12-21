use super::super::machine_calls::revocation_outcome;
use super::*;
use crate::machines::{
    RevokeOrganizationMachineEnrollmentRefusal as MachineRefusal,
    RevokeOrganizationMachineEnrollmentResult as MachineAnswer,
};
use central_link_protocol::LinkCallRefusal;

fn operation() -> RequestId {
    "019f0000-0000-7000-8000-00000000c902".parse().unwrap()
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
