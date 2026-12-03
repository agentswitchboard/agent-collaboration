//! Fresh Wake and schedule acceptance at their live recipient boundary.
use central_link_protocol::{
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

    end(socket, organization, &recipient.1).await?;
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
            sql: "SELECT session_state,state FROM actor_machine_sessions s JOIN login_machine_allowances a USING (machine_id,workspace_id) WHERE central_session_id=?",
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
    Ok(())
}

fn effects() -> Statement {
    Statement {
        sql: "SELECT (SELECT COUNT(*) FROM automation_wakes), (SELECT COUNT(*) FROM automation_schedules), (SELECT COUNT(*) FROM runtime_request_log), (SELECT COUNT(*) FROM automation_operation_receipts)",
        args: vec![],
    }
}
