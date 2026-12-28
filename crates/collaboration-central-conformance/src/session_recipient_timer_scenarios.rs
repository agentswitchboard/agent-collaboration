//! Fresh Wake and schedule acceptance at their live recipient boundary.
use central_link_protocol::{
    LinkCallRefusal, SessionRequestProof, TypedCallResult,
    schedule_rpc::{ScheduleCommandRpc, ScheduleSessionCall},
    session_lifecycle_rpc::RegisterFleetSessionRpc,
    wake_rpc::{WakeCommandRpc, WakeSessionCall},
};
use central_storage::{
    AlarmUpdate, BatchOutcome, GuardedStatement, ReadOutcome, RowExpectation, SqlValue, Statement,
    StatementBatch, StoreFailure,
};
use fleet_identity_protocol::{OrganizationId, RegisterFleetSessionReply};
use reqwest_websocket::WebSocket;
use serde_json::json;
use workspace_ids::{MachineId, SessionRef, WorkspaceId};
use workspace_model::{
    RefusalReason, Timestamp,
    central_mail::{CentralMailAnswer, CentralMailRefusal, CentralMailRequest, CentralMailResult},
    s4a_wake_wire::{WakeAnswer, WakeErrorCode, WakeErrorStage, WakeResult},
    s4b_schedule_wire::{ScheduleAnswer, ScheduleResult},
};

use crate::{
    ConformanceResult as Result,
    session_admission_scenarios::{bind, end, write},
    session_link_scenarios::{SESSION_WORKSPACE, answer, call, register},
};

pub async fn check_live_timer_recipients(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: MachineId,
    now: Timestamp,
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
    apply: impl AsyncFn(StatementBatch) -> std::result::Result<BatchOutcome, StoreFailure>,
) -> Result<()> {
    let sender = bind(socket, organization, &machine, "timer-admission-sender").await?;
    let recipient = bind(socket, organization, &machine, "timer-admission-target").await?;
    let due = Timestamp::from_timestamp((now.timestamp().div_euclid(300) + 1) * 300, 0)
        .ok_or("timer fixture time outside range")?;
    let late_binding = SessionRef {
        machine_id: machine.clone(),
        session_id: "timer-later-bound-target".parse()?,
    };
    let baseline = read(effects()).await?;
    assert_eq!(
        typed_schedule(
            &mut *socket,
            organization,
            &sender.1,
            &late_binding,
            due,
            0xe9a0
        )
        .await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        },
        "an unbound typed schedule target must be refused"
    );
    assert_eq!(read(effects()).await?, baseline);
    assert_eq!(
        read(binding_state(&sender.1)).await?.rows,
        [[SqlValue::Text("unconfirmed".into())]]
    );
    let (_, late_proof) = bind(
        socket,
        organization,
        &machine,
        late_binding.session_id.as_str(),
    )
    .await?;
    let schedule_reply =
        typed_schedule(socket, organization, &sender.1, &late_binding, due, 0xe9a0).await?;
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule, .. }) =
        answer::<ScheduleCommandRpc>(schedule_reply.clone(), organization)?.result
    else {
        return Err("the same operation must succeed once its target is bound".into());
    };
    let schedule_rows = read(Statement {
        sql: "SELECT s.automation_id,s.target_machine_id,s.target_session_id,r.operation_kind FROM automation_schedules s JOIN automation_operation_receipts r ON r.operation_id=? WHERE s.automation_id=?",
        args: vec![SqlValue::Text(schedule_operation_id(0xe9a0)), SqlValue::Text(schedule.schedule_id().to_string())],
    }).await?;
    assert_eq!(
        schedule_rows.rows,
        [[
            SqlValue::Text(schedule.schedule_id().to_string()),
            SqlValue::Text(late_binding.machine_id.to_string()),
            SqlValue::Text(late_binding.session_id.to_string()),
            SqlValue::Text("s4b_schedule_create".into()),
        ]]
    );
    assert_eq!(
        read(binding_state(&sender.1)).await?.rows,
        [[SqlValue::Text("confirmed".into())]]
    );
    let forged = SessionRequestProof {
        central_session_id: sender.1.central_session_id.clone(),
        secret: fleet_identity_protocol::SessionSecret::from_bytes(&[0xa5; 32]),
    };
    let baseline = read(effects()).await?;
    assert_eq!(
        typed_schedule(socket, organization, &forged, &late_binding, due, 0xe9a0).await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::SessionProofNotAccepted
        },
    );
    assert_eq!(read(effects()).await?, baseline);
    end(socket, organization, &late_proof).await?;
    let baseline = read(effects()).await?;
    assert_eq!(
        typed_schedule(socket, organization, &sender.1, &late_binding, due, 0xe9a0).await?,
        schedule_reply,
        "ending the schedule target must preserve the authenticated create replay"
    );
    assert_eq!(read(effects()).await?, baseline);
    let text = "timer recipient conformance";
    let old_wake = |id, target: &SessionRef| -> Result<CentralMailRequest> {
        Ok(CentralMailRequest {
            request_id: format!("019f0000-0000-7000-8000-{id:012x}").parse()?,
            operation: serde_json::from_value(json!({
                "kind":"setWake", "target":target, "text":text, "dueAt":due
            }))?,
        })
    };
    let schedule = |id, target: &SessionRef| -> Result<CentralMailRequest> {
        Ok(CentralMailRequest {
            request_id: format!("019f0000-0000-7000-8000-{id:012x}").parse()?,
            operation: serde_json::from_value(json!({
                "kind":"setAutomation", "target":target, "text":text, "timing":{"kind":"at","at":due}
            }))?,
        })
    };
    let wake_call = |id, target: &SessionRef| -> Result<_> {
        Ok(WakeSessionCall {
            session_id: sender.1.central_session_id.clone(),
            secret: sender.1.secret.clone(),
            input: serde_json::from_value(json!({
                "kind":"send", "operationId":format!("019f0000-0000-7000-8000-{id:012x}"),
                "target":target, "timing":{"kind":"at","at":due}, "expiry":{"kind":"none"},
                "text":text,"deliveryMode":"queue","onExisting":"refuse"
            }))?,
        })
    };
    let planned_wake = write(
        socket,
        0xe951,
        &sender.0,
        Some(&sender.1),
        &old_wake(0xe961_u32, &recipient.0)?,
    )
    .await?;
    assert!(
        matches!(
            planned_wake,
            CentralMailResult::Done(CentralMailAnswer::WakeSet { .. })
        ),
        "{planned_wake:?}"
    );
    let planned_schedule = write(
        socket,
        0xe952,
        &sender.0,
        Some(&sender.1),
        &schedule(0xe962_u32, &recipient.0)?,
    )
    .await?;
    assert!(
        matches!(
            planned_schedule,
            CentralMailResult::Done(CentralMailAnswer::AutomationSet { .. })
        ),
        "{planned_schedule:?}"
    );
    let typed =
        call::<WakeCommandRpc>(socket, organization, wake_call(0xe963_u32, &recipient.0)?).await?;
    assert!(matches!(
        answer::<WakeCommandRpc>(typed, organization)?.result,
        WakeResult::Answered(WakeAnswer::Created { .. })
    ));
    let baseline = read(effects()).await?.rows;

    use central_link_protocol::session_lifecycle_rpc::{
        CloseSessionRpc, ListClosedMachineSessionsRpc, ReopenSessionRpc,
    };
    use fleet_identity_protocol::{
        AttachmentGeneration, CloseFleetSession, CloseFleetSessionReply, CloseSessionTarget,
        ClosedMachineSessions, PresentedSessionSecret, ReopenFleetSession, ReopenFleetSessionReply,
        ReopenSessionTarget, SessionCloseCaller,
    };
    let session_id = recipient.1.central_session_id.clone();
    let close = |caller| CloseFleetSession {
        caller,
        target: CloseSessionTarget::CentralId {
            session_id: session_id.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
    };
    let reopen = |caller| ReopenFleetSession {
        caller,
        target: ReopenSessionTarget::CentralId {
            session_id: session_id.clone(),
            attachment_generation: AttachmentGeneration::INITIAL,
        },
    };
    let peer = SessionCloseCaller::Session {
        session_id: sender.1.central_session_id.clone(),
        presented: PresentedSessionSecret::Secret {
            secret: sender.1.secret.clone(),
        },
    };
    let denied = call::<CloseSessionRpc>(socket, organization, close(peer.clone())).await?;
    assert_eq!(
        answer::<CloseSessionRpc>(denied, organization)?,
        CloseFleetSessionReply::NotAuthorized {}
    );
    let owner = SessionCloseCaller::RouterOperator {};
    let saved = call::<CloseSessionRpc>(socket, organization, close(owner.clone())).await?;
    assert!(
        matches!(answer::<CloseSessionRpc>(saved,organization)?,CloseFleetSessionReply::Closed {central_session_id,address,..} if central_session_id==session_id && address==recipient.0)
    );
    let denied = call::<ReopenSessionRpc>(socket, organization, reopen(peer)).await?;
    assert_eq!(
        answer::<ReopenSessionRpc>(denied, organization)?,
        ReopenFleetSessionReply::NotAuthorized {}
    );
    let page = call::<ListClosedMachineSessionsRpc>(
        socket,
        organization,
        ClosedMachineSessions {
            after_closed_at: None,
            after_session_id: None,
            limit: Default::default(),
        },
    )
    .await?;
    let page = answer::<ListClosedMachineSessionsRpc>(page, organization)?;
    assert!(
        page.sessions
            .iter()
            .any(|entry| entry.central_session_id == session_id
                && entry.agent_session_id == recipient.0.session_id)
    );
    let dm = crate::session_admission_scenarios::send_request(0xea81, &recipient.0, now)?;
    assert_eq!(
        write(socket, 0xea82, &sender.0, Some(&sender.1), &dm).await?,
        CentralMailResult::Refused(CentralMailRefusal::RecipientSessionClosed {
            target: recipient.0.clone()
        })
    );
    let wake =
        call::<WakeCommandRpc>(socket, organization, wake_call(0xea83_u32, &recipient.0)?).await?;
    assert!(
        matches!(answer::<WakeCommandRpc>(wake,organization)?.result, WakeResult::Failed(error) if error.code==WakeErrorCode::RecipientSessionClosed)
    );
    let refused =
        typed_schedule(socket, organization, &sender.1, &recipient.0, due, 0xea84).await?;
    assert!(
        matches!(answer::<ScheduleCommandRpc>(refused,organization)?.result,ScheduleResult::Failed(error) if error.code==workspace_model::s4b_schedule_wire::ScheduleErrorCode::RecipientSessionClosed)
    );
    assert_eq!(read(effects()).await?.rows, baseline);
    let restored = call::<ReopenSessionRpc>(socket, organization, reopen(owner.clone())).await?;
    assert!(matches!(
        answer::<ReopenSessionRpc>(restored, organization)?,
        ReopenFleetSessionReply::Reopened { .. }
    ));
    end(socket, organization, &recipient.1).await?;
    let sealed = call::<ReopenSessionRpc>(socket, organization, reopen(owner)).await?;
    assert!(matches!(
        answer::<ReopenSessionRpc>(sealed, organization)?,
        ReopenFleetSessionReply::SessionEnded { .. }
    ));
    for (key, request) in [
        (0xe953, old_wake(0xe964_u32, &recipient.0)?),
        (0xe954, schedule(0xe965_u32, &recipient.0)?),
    ] {
        assert_eq!(
            write(socket, key, &sender.0, Some(&sender.1), &request).await?,
            CentralMailResult::Refused(CentralMailRefusal::RecipientSessionEnded {
                target: recipient.0.clone()
            })
        );
        assert_eq!(read(effects()).await?.rows, baseline);
    }
    let refused =
        call::<WakeCommandRpc>(socket, organization, wake_call(0xe966_u32, &recipient.0)?).await?;
    assert!(
        matches!(answer::<WakeCommandRpc>(refused, organization)?.result, WakeResult::Failed(error)
        if error.code == WakeErrorCode::RecipientSessionEnded)
    );
    assert_eq!(read(effects()).await?.rows, baseline);
    assert_eq!(
        typed_schedule(socket, organization, &sender.1, &recipient.0, due, 0xe9a1).await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        },
        "an ended typed schedule target must be refused"
    );
    assert_eq!(read(effects()).await?.rows, baseline);

    let recipient_home: WorkspaceId = "019f0000-0000-7000-8000-00000000e950".parse()?;
    let at = now.to_rfc3339_opts(chrono::SecondsFormat::Millis, true);
    let text = |value: &str| SqlValue::Text(value.to_owned());
    let allowance = |workspaces: &[&str]| -> Result<GuardedStatement> {
        Ok(GuardedStatement {
            statement: Statement {
                sql: crate::REPLACE_FIXTURE_ALLOWANCES_SQL,
                args: vec![
                    text(&serde_json::to_string(workspaces)?),
                    text(machine.as_str()),
                ],
            },
            expect: RowExpectation::Exactly(2),
        })
    };
    assert!(matches!(apply(StatementBatch {
        statements: vec![
            GuardedStatement {
                statement: Statement {
                    sql: "INSERT INTO directory_workspaces(workspace_id,name,state,created_at,updated_at) VALUES (?,'Timer fixture recipient home','active',?,?)",
                    args: vec![text(recipient_home.as_str()), text(&at), text(&at)],
                },
                expect: RowExpectation::Exactly(1),
            },
            allowance(&[SESSION_WORKSPACE, recipient_home.as_str()])?,
        ],
        alarm: AlarmUpdate::Unchanged,
    }).await?, BatchOutcome::Applied { .. }));
    let membership = crate::session_link_scenarios::workspace_member_batch(
        recipient_home.as_str(),
        crate::signin_fixtures::OWNER,
    );
    assert!(matches!(
        apply(membership).await?,
        BatchOutcome::Applied { .. }
    ));
    let mut registration = register("timer-withdrawn-target")?;
    registration.workspace_id = Some(recipient_home);
    let registered = call::<RegisterFleetSessionRpc>(socket, organization, registration).await?;
    let RegisterFleetSessionReply::Registered {
        central_session_id,
        address,
        ..
    } = answer::<RegisterFleetSessionRpc>(registered, organization)?
    else {
        return Err("the timer recipient must register before allowance withdrawal".into());
    };
    let cross =
        call::<WakeCommandRpc>(socket, organization, wake_call(0xe967_u32, &address)?).await?;
    assert!(matches!(
        answer::<WakeCommandRpc>(cross, organization)?.result,
        WakeResult::Answered(WakeAnswer::Created { .. })
    ));
    let cross_schedule =
        typed_schedule(socket, organization, &sender.1, &address, due, 0xe9a2).await?;
    assert!(matches!(
        answer::<ScheduleCommandRpc>(cross_schedule.clone(), organization)?.result,
        ScheduleResult::Answered(ScheduleAnswer::Created { .. })
    ));
    assert!(matches!(
        apply(StatementBatch {
            statements: vec![allowance(&[SESSION_WORKSPACE])?],
            alarm: AlarmUpdate::Unchanged,
        })
        .await?,
        BatchOutcome::Applied { .. }
    ));
    assert_eq!(
        read(Statement {
            sql: "SELECT session_state,state FROM actor_machine_sessions s JOIN login_machine_allowances a ON a.machine_id = s.current_machine_id AND a.workspace_id = s.workspace_id WHERE central_session_id=?",
            args: vec![text(central_session_id.as_str())],
        }).await?.rows,
        vec![vec![text("active"), text("withdrawn")]],
    );
    let baseline = read(effects()).await?.rows;
    for (key, request) in [
        (0xe955, old_wake(0xe968_u32, &address)?),
        (0xe956, schedule(0xe969_u32, &address)?),
    ] {
        assert_eq!(
            write(socket, key, &sender.0, Some(&sender.1), &request).await?,
            CentralMailResult::Refused(CentralMailRefusal::Workspace(
                RefusalReason::WorkspaceNotAllowed
            )),
        );
        assert_eq!(read(effects()).await?.rows, baseline);
    }
    let refused =
        call::<WakeCommandRpc>(socket, organization, wake_call(0xe96a_u32, &address)?).await?;
    assert!(
        matches!(answer::<WakeCommandRpc>(refused, organization)?.result,
        WakeResult::Failed(error) if error.code == WakeErrorCode::NotAuthorized && error.stage == WakeErrorStage::Authorization)
    );
    assert_eq!(read(effects()).await?.rows, baseline);
    assert_eq!(
        typed_schedule(socket, organization, &sender.1, &address, due, 0xe9a3).await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        },
        "a typed schedule target with withdrawn home allowance must be refused"
    );
    assert_eq!(
        typed_schedule(socket, organization, &sender.1, &address, due, 0xe9a2).await?,
        cross_schedule,
        "recipient standing guards new effects, while a proven caller can replay"
    );
    assert_eq!(read(effects()).await?.rows, baseline);
    Ok(())
}

pub async fn check_replaced_schedule_recipient(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: MachineId,
    now: Timestamp,
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
) -> Result<()> {
    let sender = bind(socket, organization, &machine, "successor-schedule-caller").await?;
    let old_target = SessionRef {
        machine_id: machine,
        session_id: "superseded-session".parse()?,
    };
    let due = Timestamp::from_timestamp((now.timestamp().div_euclid(300) + 1) * 300, 0)
        .ok_or("timer fixture time outside range")?;
    let baseline = read(effects()).await?;
    assert_eq!(
        typed_schedule(socket, organization, &sender.1, &old_target, due, 0xe9a4).await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        },
        "the current enrollment cannot schedule a target from the replaced enrollment"
    );
    assert_eq!(read(effects()).await?, baseline);
    Ok(())
}

async fn typed_schedule(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    proof: &SessionRequestProof,
    target: &SessionRef,
    due: Timestamp,
    id: u16,
) -> Result<TypedCallResult<central_link_protocol::CentralCallReply>> {
    call::<ScheduleCommandRpc>(
        socket,
        organization,
        ScheduleSessionCall {
            session_id: proof.central_session_id.clone(),
            secret: proof.secret.clone(),
            input: serde_json::from_value(json!({
                "kind":"create", "operationId":schedule_operation_id(id),
                "target":target, "timing":{"kind":"at","at":due}, "endsAt":{"kind":"none"},
                "instruction":"typed schedule recipient conformance",
                "threadOwnership":"existingSession", "runTimeoutSeconds":60,
            }))?,
        },
    )
    .await
}

fn schedule_operation_id(id: u16) -> String {
    format!("019f0000-0000-7000-8000-00000000{id:04x}")
}

fn binding_state(proof: &SessionRequestProof) -> Statement {
    Statement {
        sql: "SELECT secret_binding_state FROM actor_machine_sessions WHERE central_session_id=?",
        args: vec![SqlValue::Text(proof.central_session_id.to_string())],
    }
}

fn effects() -> Statement {
    Statement {
        sql: "SELECT (SELECT COUNT(*) FROM automation_wakes), (SELECT COUNT(*) FROM automation_schedules), (SELECT COUNT(*) FROM runtime_request_log), (SELECT COUNT(*) FROM automation_operation_receipts), (SELECT COUNT(*) FROM automation_schedule_runs), (SELECT COUNT(*) FROM engine_due_entries)",
        args: vec![],
    }
}
