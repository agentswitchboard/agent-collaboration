//! Fresh Wake and schedule acceptance at their live recipient boundary.
use central_link_protocol::wake_rpc::{WakeCommandRpc, WakeSessionCall};
use central_storage::{ReadOutcome, Statement, StoreFailure};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use serde_json::json;
use workspace_ids::MachineId;
use workspace_model::{
    Timestamp,
    central_mail::{CentralMailAnswer, CentralMailRefusal, CentralMailRequest, CentralMailResult},
    s4a_wake_wire::{WakeAnswer, WakeErrorCode, WakeResult},
};

use crate::{
    ConformanceResult as Result,
    session_admission_scenarios::{bind, end, write},
    session_link_scenarios::{answer, call},
};

pub async fn check_live_timer_recipients(
    socket: &mut WebSocket,
    organization: &OrganizationId,
    machine: MachineId,
    now: Timestamp,
    read: impl AsyncFn(Statement) -> std::result::Result<ReadOutcome, StoreFailure>,
) -> Result<()> {
    let sender = bind(socket, organization, &machine, "timer-admission-sender").await?;
    let recipient = bind(socket, organization, &machine, "timer-admission-target").await?;
    let due = Timestamp::from_timestamp((now.timestamp().div_euclid(300) + 1) * 300, 0)
        .ok_or("timer fixture time outside range")?;
    let text = "timer recipient conformance";
    let old_wake = |id| -> Result<CentralMailRequest> {
        Ok(CentralMailRequest {
            request_id: format!("019f0000-0000-7000-8000-{id:012x}").parse()?,
            operation: serde_json::from_value(json!({
                "kind":"setWake", "target":recipient.0, "text":text, "dueAt":due
            }))?,
        })
    };
    let schedule = |id| -> Result<CentralMailRequest> {
        Ok(CentralMailRequest {
            request_id: format!("019f0000-0000-7000-8000-{id:012x}").parse()?,
            operation: serde_json::from_value(json!({
                "kind":"setAutomation", "target":recipient.0, "text":text, "timing":{"kind":"at","at":due}
            }))?,
        })
    };
    let wake_call = |id| -> Result<_> {
        Ok(WakeSessionCall {
            session_id: sender.1.central_session_id.clone(),
            secret: sender.1.secret.clone(),
            input: serde_json::from_value(json!({
                "kind":"send", "operationId":format!("019f0000-0000-7000-8000-{id:012x}"),
                "target":recipient.0, "timing":{"kind":"at","at":due}, "expiry":{"kind":"none"},
                "text":text,"deliveryMode":"queue","onExisting":"refuse"
            }))?,
        })
    };
    let planned_wake = write(
        socket,
        0xe951,
        &sender.0,
        Some(&sender.1),
        &old_wake(0xe961_u32)?,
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
        &schedule(0xe962_u32)?,
    )
    .await?;
    assert!(
        matches!(
            planned_schedule,
            CentralMailResult::Done(CentralMailAnswer::AutomationSet { .. })
        ),
        "{planned_schedule:?}"
    );
    let typed = call::<WakeCommandRpc>(socket, organization, wake_call(0xe963_u32)?).await?;
    assert!(matches!(
        answer::<WakeCommandRpc>(typed, organization)?.result,
        WakeResult::Answered(WakeAnswer::Created { .. })
    ));
    let baseline = read(effects()).await?.rows;

    end(socket, organization, &recipient.1).await?;
    for (key, request) in [
        (0xe953, old_wake(0xe964_u32)?),
        (0xe954, schedule(0xe965_u32)?),
    ] {
        assert_eq!(
            write(socket, key, &sender.0, Some(&sender.1), &request).await?,
            CentralMailResult::Refused(CentralMailRefusal::RecipientSessionEnded {
                target: recipient.0.clone()
            })
        );
        assert_eq!(read(effects()).await?.rows, baseline);
    }
    let refused = call::<WakeCommandRpc>(socket, organization, wake_call(0xe966_u32)?).await?;
    assert!(
        matches!(answer::<WakeCommandRpc>(refused, organization)?.result, WakeResult::Failed(error)
        if error.code == WakeErrorCode::RecipientSessionEnded)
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
