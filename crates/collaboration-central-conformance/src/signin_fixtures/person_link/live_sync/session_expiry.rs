//! The same pending row can expire during a machine operation or a person's
//! late write. A separate web socket must see the commit even on refusal.
use super::super::organization_reads::call_reply;
use super::{
    NOW_SECONDS, PersonLinkEdgeHost, enrolled_workspace, expect, fresh_request_id, raise_session,
    subscribe, web,
};
use crate::{
    ConformanceResult as Result,
    session_link_scenarios::{answer, call},
};
use central_link_protocol::{
    person_link_rpc::SessionFullAccessTarget,
    session_action_approval_rpc::{
        SessionActionApprovalOp as Op, SessionActionApprovalRefusal as Refusal,
        SessionActionApprovalReply as Reply, SessionActionApprovalRpc,
    },
};
use reqwest_websocket::WebSocket;
use serde_json::{Value, json};
use workspace_model::workspace_membership::JoinRequestState;

#[derive(Clone, Copy)]
pub enum ExpiryTrigger {
    MachineCheck,
    LateDecision,
    ReusePending,
    ReuseApproved,
    ConsumeFullAccess,
}

async fn machine_call(socket: &mut WebSocket, org: &str, op: Op) -> Result<Reply> {
    let organization = org.to_owned().try_into()?;
    let result = call::<SessionActionApprovalRpc>(socket, &organization, op).await?;
    answer::<SessionActionApprovalRpc>(result, &organization)
}

fn admission(workspace: &str) -> Result<Op> {
    Ok(Op::RequestSessionAdmission {
        operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
        workspace_id: workspace.parse()?,
        agent_session_id: "reusable-chat".parse()?,
        harness: fleet_identity_protocol::HarnessKind::Codex,
    })
}

async fn decide(person: &mut WebSocket, org: &str, approval: &str) -> Result<Value> {
    call_reply(
        person,
        12,
        org,
        "personSessionApproval",
        json!({
            "operation":"decideSessionApproval", "operationId":fresh_request_id(NOW_SECONDS)?,
            "approvalId":approval, "decision":"approve"
        }),
    )
    .await
}

async fn one_notice(observer: &mut WebSocket) -> Result<()> {
    expect(
        observer,
        json!({"kind":"centralChanged","topics":["approvals"]}),
    )
    .await?;
    // The acknowledgement must be next, with no duplicate notice ahead of it.
    subscribe(observer, &["approvals"], &["approvals"]).await
}

pub async fn check(host: &impl PersonLinkEdgeHost, trigger: ExpiryTrigger) -> Result<()> {
    let (mut person, mut machine, workspace) = enrolled_workspace(host).await?;
    let org = host.organization();
    let mut observer = web(host, true, 7200).await?;
    subscribe(&mut observer, &["approvals"], &["approvals"]).await?;

    let target = SessionFullAccessTarget::CreateSession {
        endpoint_id: "claude-local".to_owned().try_into()?,
        operation_id: "create-once".to_owned().try_into()?,
        mode: "bypassPermissions".to_owned().try_into()?,
    };
    let due = if matches!(trigger, ExpiryTrigger::ConsumeFullAccess) {
        let raised = machine_call(
            &mut machine,
            org,
            Op::RequestSessionFullAccess {
                operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                workspace_id: workspace.parse()?,
                target: target.clone(),
                requested_by_session_id: None,
                note: None,
            },
        )
        .await?;
        let Reply::Pending { approval } = raised else {
            return Err(format!("expected pending full access, got {raised:?}").into());
        };
        approval.approval_id.to_string()
    } else {
        raise_session(&mut machine, org, &workspace).await?
    };
    one_notice(&mut observer).await?;

    let reusable = if matches!(
        trigger,
        ExpiryTrigger::ReuseApproved | ExpiryTrigger::ReusePending
    ) {
        let Reply::Pending { approval } =
            machine_call(&mut machine, org, admission(&workspace)?).await?
        else {
            return Err("missing second pending admission".into());
        };
        assert_ne!(approval.approval_id.as_str(), due);
        one_notice(&mut observer).await?;
        if matches!(trigger, ExpiryTrigger::ReuseApproved) {
            let result = decide(&mut person, org, approval.approval_id.as_str()).await?;
            assert_eq!(result.pointer("/approval/state"), Some(&json!("approved")));
            one_notice(&mut observer).await?;
        }
        Some(approval.approval_id)
    } else {
        None
    };

    host.execute("UPDATE durable_action_approvals SET expires_at=created_at WHERE approval_id=? AND state='pending'", &[&due]).await?;
    match trigger {
        ExpiryTrigger::MachineCheck => {
            let checked = machine_call(
                &mut machine,
                org,
                Op::CheckSessionActionApproval {
                    approval_id: due.parse()?,
                },
            )
            .await?;
            assert!(
                matches!(checked, Reply::Status { ref approval } if approval.state == JoinRequestState::Expired && approval.approval_id.as_str() == due),
                "{checked:?}"
            );
        }
        ExpiryTrigger::LateDecision => {
            let result = decide(&mut person, org, &due).await?;
            assert_eq!(
                result,
                json!({"result":"refused","reason":{"kind":"approvalAlreadyTerminal"}})
            );
        }
        ExpiryTrigger::ReusePending | ExpiryTrigger::ReuseApproved => {
            let reply = machine_call(&mut machine, org, admission(&workspace)?).await?;
            match (trigger, reply) {
                (ExpiryTrigger::ReusePending, Reply::Pending { approval })
                | (ExpiryTrigger::ReuseApproved, Reply::Status { approval }) => {
                    assert_eq!(Some(approval.approval_id), reusable)
                }
                (_, other) => return Err(format!("wrong reuse response: {other:?}").into()),
            }
        }
        ExpiryTrigger::ConsumeFullAccess => {
            let consumed = machine_call(
                &mut machine,
                org,
                Op::ConsumeSessionFullAccess {
                    operation_id: fresh_request_id(NOW_SECONDS)?.parse()?,
                    approval_id: due.parse()?,
                    workspace_id: workspace.parse()?,
                    target,
                },
            )
            .await?;
            assert_eq!(
                consumed,
                Reply::Refused {
                    reason: Refusal::ApprovalExpired {}
                }
            );
        }
    }
    assert_eq!(
        host.rows(
            "SELECT json_array(approval_id) FROM durable_action_approvals WHERE state='expired'"
        )
        .await?,
        [json!([due])]
    );
    one_notice(&mut observer).await?;
    // A later check observes the same terminal state without a second commit.
    let checked = machine_call(
        &mut machine,
        org,
        Op::CheckSessionActionApproval {
            approval_id: due.parse()?,
        },
    )
    .await?;
    assert!(
        matches!(checked, Reply::Status { approval } if approval.state == JoinRequestState::Expired)
    );
    subscribe(&mut observer, &[], &[]).await
}
