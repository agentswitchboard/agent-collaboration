use std::sync::Mutex;

use central_link_protocol::{
    CentralCall, CentralCallReply, CentralLinkRpc, DataFrame, FrameDirection, LinkCallRefusal,
    LinkFrame, TypedCallResult, decode_text, encode_text,
    person_link_rpc::{
        ListOrganizationWorkspacesRpc, ListPersonApprovalsRpc, OrganizationWorkspacePage,
    },
};
use fleet_rpc::Envelope;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum ApprovalRelayFault {
    RepeatListCursor,
    WrongDecideReply,
    MalformedDecideReply,
    DropSavedDecision,
    RefuseSavedDecisionOnSocket {
        socket: usize,
    },
    /// Central's answer to an allowance change on `socket` is dropped and the
    /// socket closes with the reconnect code, so the client replays the call.
    CloseForReconnectAfterAllowanceOnSocket {
        socket: usize,
    },
    /// Central's answer to a workspace-collaboration call on `close_socket` is dropped and the
    /// socket closes with the reconnect code; then the replayed call on `refuse_socket` is
    /// refused with `LinkCallRefusal::NotPermitted`.
    CloseForReconnectThenRefuseCollaborationNotPermitted {
        close_socket: usize,
        refuse_socket: usize,
    },
    /// Central's answer to a Switchboard-bot call on `close_socket` is dropped and the socket
    /// closes with the reconnect code; then the replayed call on `refuse_socket` is refused with
    /// `LinkCallRefusal::NotPermitted`.
    CloseForReconnectThenRefuseSwitchboardBotNotPermitted {
        close_socket: usize,
        refuse_socket: usize,
    },
}

/// Whether `text` is Central's answer to an allowance or collaboration change that the
/// scripted fault drops before closing `socket` for reconnect.
pub(super) fn closes_after_allowance_reply(
    fault: &Mutex<Option<ApprovalRelayFault>>,
    socket: usize,
    text: &str,
) -> bool {
    let mut fault = fault.lock().unwrap();
    let Ok(LinkFrame::Data(DataFrame::CentralCallReply { result, .. })) =
        decode_text(text, FrameDirection::ToRouter)
    else {
        return false;
    };
    match *fault {
        Some(ApprovalRelayFault::CloseForReconnectAfterAllowanceOnSocket { socket: expected })
            if expected == socket =>
        {
            let answers_allowance = matches!(
                *result,
                TypedCallResult::Answered {
                    reply: CentralCallReply::SetMachineWorkspaceAllowance(_)
                }
            );
            if answers_allowance {
                *fault = None;
            }
            answers_allowance
        }
        Some(ApprovalRelayFault::CloseForReconnectThenRefuseCollaborationNotPermitted {
            close_socket,
            ..
        }) if close_socket == socket => matches!(
            *result,
            TypedCallResult::Answered {
                reply: CentralCallReply::WorkspaceCollaboration(_)
            }
        ),
        Some(ApprovalRelayFault::CloseForReconnectThenRefuseSwitchboardBotNotPermitted {
            close_socket,
            ..
        }) if close_socket == socket => matches!(
            *result,
            TypedCallResult::Answered {
                reply: CentralCallReply::SwitchboardBot(_)
            }
        ),
        _ => false,
    }
}

pub(super) fn scripted_approval_reply(
    fault: &Mutex<Option<ApprovalRelayFault>>,
    request: &CentralCall,
) -> Option<CentralCallReply> {
    let mut fault = fault.lock().unwrap();
    let (Some(ApprovalRelayFault::RepeatListCursor), CentralCall::ListPersonApprovals(request)) =
        (*fault, request)
    else {
        return None;
    };
    let cursor = request.body.cursor.clone()?;
    *fault = None;
    Some(ListPersonApprovalsRpc::reply(Envelope {
        target: request.target.clone(),
        body: approval_request_protocol::ApprovalListReply::Page {
            items: Vec::new(),
            next: Some(cursor),
        },
    }))
}

pub(super) fn approval_reply_with_fault(
    fault: &Mutex<Option<ApprovalRelayFault>>,
    socket: usize,
    mut text: String,
) -> Option<String> {
    let mut fault = fault.lock().unwrap();
    let Some(requested) = *fault else {
        return Some(text);
    };
    if let ApprovalRelayFault::RefuseSavedDecisionOnSocket { socket: expected } = requested
        && socket != expected
    {
        return Some(text);
    }
    if let ApprovalRelayFault::CloseForReconnectAfterAllowanceOnSocket { .. } = requested {
        return Some(text);
    }
    if let ApprovalRelayFault::CloseForReconnectThenRefuseCollaborationNotPermitted {
        refuse_socket,
        ..
    } = requested
    {
        if socket != refuse_socket {
            return Some(text);
        }
        let Ok(LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result,
        })) = decode_text(&text, FrameDirection::ToRouter)
        else {
            return Some(text);
        };
        if !matches!(
            *result,
            TypedCallResult::Answered {
                reply: CentralCallReply::WorkspaceCollaboration(_)
            }
        ) {
            return Some(text);
        }
        *fault = None;
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            }),
        });
        return Some(encode_text(&frame, FrameDirection::ToRouter).unwrap());
    }
    if let ApprovalRelayFault::CloseForReconnectThenRefuseSwitchboardBotNotPermitted {
        refuse_socket,
        ..
    } = requested
    {
        if socket != refuse_socket {
            return Some(text);
        }
        let Ok(LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result,
        })) = decode_text(&text, FrameDirection::ToRouter)
        else {
            return Some(text);
        };
        if !matches!(
            *result,
            TypedCallResult::Answered {
                reply: CentralCallReply::SwitchboardBot(_)
            }
        ) {
            return Some(text);
        }
        *fault = None;
        let frame = LinkFrame::Data(DataFrame::CentralCallReply {
            correlation_id,
            result: Box::new(TypedCallResult::Refused {
                reason: LinkCallRefusal::NotPermitted,
            }),
        });
        return Some(encode_text(&frame, FrameDirection::ToRouter).unwrap());
    }
    let Ok(LinkFrame::Data(DataFrame::CentralCallReply {
        correlation_id,
        result,
    })) = decode_text(&text, FrameDirection::ToRouter)
    else {
        return Some(text);
    };
    let TypedCallResult::Answered {
        reply: CentralCallReply::DecidePersonApproval(reply),
    } = *result
    else {
        return Some(text);
    };
    if !matches!(
        reply.body,
        approval_request_protocol::ApprovalDecideReply::SavedDecision { .. }
    ) {
        return Some(text);
    }
    *fault = None;
    match requested {
        ApprovalRelayFault::RepeatListCursor
        | ApprovalRelayFault::CloseForReconnectAfterAllowanceOnSocket { .. }
        | ApprovalRelayFault::CloseForReconnectThenRefuseCollaborationNotPermitted { .. }
        | ApprovalRelayFault::CloseForReconnectThenRefuseSwitchboardBotNotPermitted { .. } => {
            *fault = Some(requested);
            Some(text)
        }
        ApprovalRelayFault::MalformedDecideReply => {
            text.truncate(1);
            Some(text)
        }
        ApprovalRelayFault::DropSavedDecision => None,
        ApprovalRelayFault::RefuseSavedDecisionOnSocket { .. } => {
            let frame = LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result: Box::new(TypedCallResult::Refused {
                    reason: LinkCallRefusal::CentralFault,
                }),
            });
            Some(encode_text(&frame, FrameDirection::ToRouter).unwrap())
        }
        ApprovalRelayFault::WrongDecideReply => {
            let wrong = ListOrganizationWorkspacesRpc::reply(Envelope {
                target: reply.target,
                body: OrganizationWorkspacePage {
                    workspaces: Vec::new(),
                    next: None,
                },
            });
            let frame = LinkFrame::Data(DataFrame::CentralCallReply {
                correlation_id,
                result: Box::new(TypedCallResult::Answered { reply: wrong }),
            });
            Some(encode_text(&frame, FrameDirection::ToRouter).unwrap())
        }
    }
}
