//! Transport replies for the admitted Person link.
use super::PersonLinkReply;
use crate::PersonApprovalAnswer;
use central_link_protocol::{
    CentralCallReply, CentralLinkRpc, CorrelationId, DataFrame, LinkCallRefusal, LinkFrame,
    TypedCallResult,
    person_link_rpc::{DecidePersonApprovalRpc, ListPersonApprovalsRpc, ReadPersonApprovalRpc},
};
use central_storage::StoreFailure;
use fleet_identity_protocol::OrganizationId;
use fleet_rpc::Envelope;
use fleet_signin::person_proof::AdmissionRefusal;

pub(super) fn organization_read_reply<Rpc: CentralLinkRpc>(
    correlation_id: CorrelationId,
    target: Rpc::Target,
    answer: Result<Rpc::Reply, StoreFailure>,
) -> PersonLinkReply {
    let result = match answer {
        Ok(body) => TypedCallResult::Answered {
            reply: Rpc::reply(Envelope { target, body }),
        },
        Err(_) => TypedCallResult::Refused {
            reason: LinkCallRefusal::CentralFault,
        },
    };
    person_call_reply(correlation_id, result)
}

/// A write that may have committed before its answer was lost, or before its
/// alarm published, gets no answer: `CentralFault` would claim a rollback, and a
/// retry with the same operation reads the stored outcome.
pub(super) fn committed_write_reply<Rpc: CentralLinkRpc>(
    correlation_id: CorrelationId,
    target: Rpc::Target,
    answer: Result<Rpc::Reply, StoreFailure>,
) -> Result<PersonLinkReply, StoreFailure> {
    match answer {
        Err(error @ (StoreFailure::AnswerLost | StoreFailure::AlarmUnpublishable { .. })) => {
            Err(error)
        }
        answer => Ok(organization_read_reply::<Rpc>(
            correlation_id,
            target,
            answer,
        )),
    }
}

pub(super) fn person_call_reply(
    correlation_id: CorrelationId,
    result: TypedCallResult<CentralCallReply>,
) -> PersonLinkReply {
    PersonLinkReply::Frames(vec![LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result: Box::new(result),
    })])
}

pub(super) fn approval_reply(
    correlation: CorrelationId,
    organization: &OrganizationId,
    answer: PersonApprovalAnswer,
) -> PersonLinkReply {
    let target = organization.clone();
    let reply = match answer {
        PersonApprovalAnswer::Lease(answer) => {
            use central_link_protocol::person_link_rpc::{
                GrantApprovalLeaseRpc, ListApprovalLeasesRpc, RevokeApprovalLeaseRpc,
            };
            use fleet_approvals::LeaseAnswer;
            match answer {
                LeaseAnswer::Grant(body) => GrantApprovalLeaseRpc::reply(Envelope { target, body }),
                LeaseAnswer::Revoke(body) => {
                    RevokeApprovalLeaseRpc::reply(Envelope { target, body })
                }
                LeaseAnswer::List(body) => ListApprovalLeasesRpc::reply(Envelope { target, body }),
            }
        }
        PersonApprovalAnswer::List(body) => {
            ListPersonApprovalsRpc::reply(Envelope { target, body })
        }
        PersonApprovalAnswer::Read(body) => ReadPersonApprovalRpc::reply(Envelope { target, body }),
        PersonApprovalAnswer::Decide(body) => {
            DecidePersonApprovalRpc::reply(Envelope { target, body })
        }
        PersonApprovalAnswer::Refused(AdmissionRefusal::NotPermitted) => {
            return person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::NotPermitted,
                },
            );
        }
        PersonApprovalAnswer::Refused(
            AdmissionRefusal::Expired | AdmissionRefusal::RefreshRequired,
        ) => {
            return PersonLinkReply::Reconnect;
        }
        PersonApprovalAnswer::Refused(
            AdmissionRefusal::AuthorizationSyncRequired
            | AdmissionRefusal::SecondFactorRequired
            | AdmissionRefusal::RequestTime
            | AdmissionRefusal::RequestReused,
        ) => {
            return person_call_reply(
                correlation,
                TypedCallResult::Refused {
                    reason: LinkCallRefusal::CentralFault,
                },
            );
        }
    };
    person_call_reply(correlation, TypedCallResult::Answered { reply })
}
