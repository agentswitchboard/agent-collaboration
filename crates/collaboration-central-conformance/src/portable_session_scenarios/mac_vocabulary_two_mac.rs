//! Shared two-Mac vocabulary scenario run on both Tokio and Cloudflare hosts.

use std::future::Future;

use central_link_protocol::{
    CentralLinkRpc, ReceiptKind, TypedCallResult,
    message_wait_rpc::MessageStatusDetailRpc,
    schedule_rpc::{ScheduleCommandRpc, ScheduleSessionCall},
    wake_rpc::{WakeCommandRpc, WakeSessionCall},
};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use serde_json::json;
use workspace_ids::{AutomationId, SessionRef};
use workspace_model::{
    Timestamp,
    central_mail::{
        CentralMailAnswer, CentralMailRefusal, CentralMailResult, MessageOutcome, MessageRefusal,
        MessageStatus,
    },
    s4a_wake_wire::{WakeErrorCode, WakeResult},
    s4b_schedule_wire::{
        MissedReason, ScheduleAnswer, ScheduleErrorClass, ScheduleErrorCode, ScheduleFieldName,
        ScheduleResult,
    },
};

use super::{
    super::{
        BoundSession, MACHINE_B, PortableSessionFixture, call_central, queue_direct_mail_id,
        receive_delivery, register_ordinary, send_direct_mail, send_receipt, utc, uuid_key,
    },
    OldMacReader,
    helpers::{
        close_session, create_schedule_on_new, create_schedule_on_old, query_new_message_status,
        receive_new_delivery_outcome, renew_new_socket, schedule_create_call, wake_send_call,
    },
};
use crate::ConformanceResult as Result;

/// Shared two-Mac vocabulary scenario run on both Tokio and Cloudflare hosts:
/// open-then-closed direct mail (`DeliveryOutcome` + `MessageStatus` +
/// `MessageStatusDetail`), missed schedule runs (`runsList` + `runShow`),
/// closed-session refusals (message, wake, schedule), same physical socket,
/// token renewal on both Macs, and an optional post-renewal hook (Cloudflare
/// hibernation eviction).
pub async fn run_two_mac_vocabulary_scenario<F, Fut>(
    fixture: &impl PortableSessionFixture,
    recheck_after_hook: bool,
    after_renewal: F,
) -> Result<()>
where
    F: FnOnce() -> Fut,
    Fut: Future<Output = Result<()>>,
{
    let org = fixture.organization_id()?;
    let workspace = fixture.workspace_id()?;
    let new_mac = fixture.machine_a()?;
    let old_mac = fixture
        .enroll_machine(MACHINE_B, &uuid_key(0xf301), true)
        .await?;

    let mut new_socket = fixture.connect_machine(&new_mac.bearer, &[]).await?;
    let mut old_reader = OldMacReader::new(
        fixture
            .connect_machine_with_headers(&old_mac.bearer, &[])
            .await?,
    )?;

    let target = register_ordinary(
        &mut new_socket,
        &org,
        &workspace,
        &new_mac,
        "vocab-target-open",
        0xf310,
    )
    .await?;
    let new_sender = register_ordinary(
        &mut new_socket,
        &org,
        &workspace,
        &new_mac,
        "vocab-new-sender",
        0xf312,
    )
    .await?;
    let old_sender = old_reader
        .register_ordinary(&org, &workspace, &old_mac, "vocab-old-sender", 0xf314)
        .await?;

    let now = utc(fixture.now_seconds())?;
    let due_secs = (fixture.now_seconds().div_euclid(300) + 1) * 300;
    let due = utc(due_secs)?;

    // Queue direct messages from both Macs while the target is still open.
    let CentralMailResult::Done(CentralMailAnswer::Queued { message_id: m_old }) = old_reader
        .send_direct_mail(&old_sender, &target.address, "open mail old", now, 0xf320)
        .await?
    else {
        return Err("old Mac message to open target was not queued".into());
    };
    let (delivered_old, gen_old) = receive_delivery(&mut new_socket).await?;
    assert_eq!(delivered_old.message_id(), &m_old);

    let m_new = queue_direct_mail_id(
        &mut new_socket,
        &new_sender,
        &target.address,
        "open mail new",
        now,
        0xf324,
    )
    .await?;
    let (delivered_new, gen_new) = receive_delivery(&mut new_socket).await?;
    assert_eq!(delivered_new.message_id(), &m_new);

    // Create one schedule per sender while the target is still open so closing
    // it causes both to record Missed(SessionClosed) at the next 5-minute mark.
    let sched_old = create_schedule_on_old(
        &mut old_reader,
        &org,
        &old_sender,
        &target.address,
        due,
        0xf330,
    )
    .await?;
    let sched_new = create_schedule_on_new(
        &mut new_socket,
        &org,
        &new_sender,
        &target.address,
        due,
        0xf332,
    )
    .await?;

    // Close the target session on the new Mac and refuse both in-flight messages as SessionClosed.
    close_session(&mut new_socket, &org, &target, 0xf336).await?;
    send_receipt(
        &mut new_socket,
        &m_old,
        ReceiptKind::Refused {
            reason: MessageRefusal::SessionClosed,
        },
        gen_old,
        0xf338,
    )
    .await?;
    send_receipt(
        &mut new_socket,
        &m_new,
        ReceiptKind::Refused {
            reason: MessageRefusal::SessionClosed,
        },
        gen_new,
        0xf33a,
    )
    .await?;

    // Old Mac receives DeliveryOutcome, MessageStatus, and MessageStatusDetail with UnknownSession.
    assert_eq!(
        old_reader.receive_delivery_outcome(&m_old).await?,
        MessageOutcome::Refused {
            reason: MessageRefusal::UnknownSession
        }
    );
    assert_eq!(
        old_reader
            .query_message_status(&old_sender, &m_old, 0xf340)
            .await?,
        MessageStatus::Refused {
            reason: MessageRefusal::UnknownSession
        }
    );
    let old_detail = old_reader
        .call_central::<MessageStatusDetailRpc>(
            org.clone(),
            WakeSessionCall {
                session_id: old_sender.central_session_id.clone(),
                secret: old_sender.secret.clone(),
                input: m_old.clone(),
            },
            0xf342,
        )
        .await?;
    let TypedCallResult::Answered { reply } = old_detail else {
        return Err(format!("old Mac MessageStatusDetail failed: {old_detail:?}").into());
    };
    let detail = MessageStatusDetailRpc::take_reply(reply)
        .ok_or("detail reply")?
        .body
        .detail
        .ok_or("missing detail for old Mac")?;
    assert_eq!(
        detail.status,
        MessageStatus::Refused {
            reason: MessageRefusal::UnknownSession
        }
    );

    // New Mac receives DeliveryOutcome, MessageStatus, and MessageStatusDetail with SessionClosed.
    assert_eq!(
        receive_new_delivery_outcome(&mut new_socket, &m_new).await?,
        MessageOutcome::Refused {
            reason: MessageRefusal::SessionClosed
        }
    );
    assert_eq!(
        query_new_message_status(&mut new_socket, &new_sender, &m_new, 0xf344).await?,
        MessageStatus::Refused {
            reason: MessageRefusal::SessionClosed
        }
    );
    let new_detail = call_central::<MessageStatusDetailRpc>(
        &mut new_socket,
        org.clone(),
        WakeSessionCall {
            session_id: new_sender.central_session_id.clone(),
            secret: new_sender.secret.clone(),
            input: m_new.clone(),
        },
        0xf346,
    )
    .await?;
    let TypedCallResult::Answered { reply } = new_detail else {
        return Err(format!("new Mac MessageStatusDetail failed: {new_detail:?}").into());
    };
    let detail = MessageStatusDetailRpc::take_reply(reply)
        .ok_or("detail reply")?
        .body
        .detail
        .ok_or("missing detail for new Mac")?;
    assert_eq!(
        detail.status,
        MessageStatus::Refused {
            reason: MessageRefusal::SessionClosed
        }
    );

    // Advance to the schedule due mark so both schedules record a missed run.
    let advance_secs = u64::try_from((due_secs - fixture.now_seconds()).max(1))?;
    fixture.advance(advance_secs).await?;
    fixture.observe_due_alarm().await?;

    // Old Mac lists and shows its missed run -> SessionGone; new Mac -> SessionClosed.
    check_missed_run_old(&mut old_reader, &org, &old_sender, &sched_old, 0xf350).await?;
    check_missed_run_new(&mut new_socket, &org, &new_sender, &sched_new, 0xf354).await?;

    // Closed-session refusals (message, wake, schedule) on both Macs.
    let now_after = utc(fixture.now_seconds())?;
    let next_due = utc((fixture.now_seconds().div_euclid(300) + 1) * 300)?;
    check_closed_refusals_old(
        &mut old_reader,
        &org,
        &old_sender,
        &target.address,
        now_after,
        next_due,
        0xf360,
    )
    .await?;
    check_closed_refusals_new(
        &mut new_socket,
        &org,
        &new_sender,
        &target.address,
        now_after,
        next_due,
        0xf370,
    )
    .await?;

    // Same physical connection is still open on old Mac.
    assert!(!old_reader.is_dropped());
    old_reader.heartbeat().await?;

    // Renew tokens on BOTH Macs and confirm vocabulary is preserved (not reset to 0).
    let fresh_old = fixture.refresh_machine(&old_mac).await?;
    let fresh_new = fixture.refresh_machine(&new_mac).await?;
    old_reader.renew(&fresh_old, 0xf380).await?;
    renew_new_socket(&mut new_socket, &fresh_new, 0xf382).await?;

    assert_eq!(
        old_reader
            .send_direct_mail(
                &old_sender,
                &target.address,
                "after renew old",
                now_after,
                0xf384
            )
            .await?,
        CentralMailResult::Refused(CentralMailRefusal::UnknownSession {
            target: target.address.clone()
        })
    );
    assert_eq!(
        send_direct_mail(
            &mut new_socket,
            &new_sender,
            &target.address,
            "after renew new",
            now_after,
            0xf386,
        )
        .await?,
        CentralMailResult::Refused(CentralMailRefusal::RecipientSessionClosed {
            target: target.address.clone()
        })
    );

    // Optional host-specific step (Cloudflare hibernation eviction).
    after_renewal().await?;
    if recheck_after_hook {
        assert_eq!(
            old_reader
                .send_direct_mail(
                    &old_sender,
                    &target.address,
                    "after evict old",
                    now_after,
                    0xf390,
                )
                .await?,
            CentralMailResult::Refused(CentralMailRefusal::UnknownSession {
                target: target.address.clone()
            })
        );
        assert_eq!(
            send_direct_mail(
                &mut new_socket,
                &new_sender,
                &target.address,
                "after evict new",
                now_after,
                0xf392,
            )
            .await?,
            CentralMailResult::Refused(CentralMailRefusal::RecipientSessionClosed {
                target: target.address.clone()
            })
        );
    }

    assert!(!old_reader.is_dropped());
    old_reader.heartbeat().await?;
    Ok(())
}

async fn check_missed_run_old(
    reader: &mut OldMacReader,
    org: &OrganizationId,
    sender: &BoundSession,
    schedule_id: &AutomationId,
    key: u32,
) -> Result<()> {
    let list_call = ScheduleSessionCall {
        session_id: sender.central_session_id.clone(),
        secret: sender.secret.clone(),
        input: serde_json::from_value(json!({
            "kind": "runsList",
            "scheduleId": schedule_id,
            "state": "missed",
            "limit": 10,
            "afterRunId": null
        }))?,
    };
    let TypedCallResult::Answered { reply } = reader
        .call_central::<ScheduleCommandRpc>(org.clone(), list_call, key)
        .await?
    else {
        return Err("old Mac runsList not answered".into());
    };
    let ScheduleResult::Answered(ScheduleAnswer::RunsListed { runs, .. }) =
        ScheduleCommandRpc::take_reply(reply)
            .ok_or("runsList reply")?
            .body
            .result
    else {
        return Err("old Mac runsList failed".into());
    };
    let [listed_run] = runs.as_slice() else {
        return Err(format!("old Mac expected 1 missed run, got {}", runs.len()).into());
    };
    assert_eq!(listed_run.missed_reason(), Some(MissedReason::SessionGone));

    let show_call = ScheduleSessionCall {
        session_id: sender.central_session_id.clone(),
        secret: sender.secret.clone(),
        input: serde_json::from_value(json!({
            "kind": "runShow",
            "runId": listed_run.run_id()
        }))?,
    };
    let TypedCallResult::Answered { reply } = reader
        .call_central::<ScheduleCommandRpc>(org.clone(), show_call, key + 1)
        .await?
    else {
        return Err("old Mac runShow not answered".into());
    };
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run, .. }) =
        ScheduleCommandRpc::take_reply(reply)
            .ok_or("runShow reply")?
            .body
            .result
    else {
        return Err("old Mac runShow failed".into());
    };
    assert_eq!(run.missed_reason(), Some(MissedReason::SessionGone));
    Ok(())
}

async fn check_missed_run_new(
    socket: &mut WebSocket,
    org: &OrganizationId,
    sender: &BoundSession,
    schedule_id: &AutomationId,
    key: u32,
) -> Result<()> {
    let list_call = ScheduleSessionCall {
        session_id: sender.central_session_id.clone(),
        secret: sender.secret.clone(),
        input: serde_json::from_value(json!({
            "kind": "runsList",
            "scheduleId": schedule_id,
            "state": "missed",
            "limit": 10,
            "afterRunId": null
        }))?,
    };
    let TypedCallResult::Answered { reply } =
        call_central::<ScheduleCommandRpc>(socket, org.clone(), list_call, key).await?
    else {
        return Err("new Mac runsList not answered".into());
    };
    let ScheduleResult::Answered(ScheduleAnswer::RunsListed { runs, .. }) =
        ScheduleCommandRpc::take_reply(reply)
            .ok_or("runsList reply")?
            .body
            .result
    else {
        return Err("new Mac runsList failed".into());
    };
    let [listed_run] = runs.as_slice() else {
        return Err(format!("new Mac expected 1 missed run, got {}", runs.len()).into());
    };
    assert_eq!(
        listed_run.missed_reason(),
        Some(MissedReason::SessionClosed)
    );

    let show_call = ScheduleSessionCall {
        session_id: sender.central_session_id.clone(),
        secret: sender.secret.clone(),
        input: serde_json::from_value(json!({
            "kind": "runShow",
            "runId": listed_run.run_id()
        }))?,
    };
    let TypedCallResult::Answered { reply } =
        call_central::<ScheduleCommandRpc>(socket, org.clone(), show_call, key + 1).await?
    else {
        return Err("new Mac runShow not answered".into());
    };
    let ScheduleResult::Answered(ScheduleAnswer::RunShown { run, .. }) =
        ScheduleCommandRpc::take_reply(reply)
            .ok_or("runShow reply")?
            .body
            .result
    else {
        return Err("new Mac runShow failed".into());
    };
    assert_eq!(run.missed_reason(), Some(MissedReason::SessionClosed));
    Ok(())
}

async fn check_closed_refusals_old(
    reader: &mut OldMacReader,
    org: &OrganizationId,
    sender: &BoundSession,
    target: &SessionRef,
    now: Timestamp,
    due: Timestamp,
    key: u32,
) -> Result<()> {
    assert_eq!(
        reader
            .send_direct_mail(sender, target, "closed mail old", now, key)
            .await?,
        CentralMailResult::Refused(CentralMailRefusal::UnknownSession {
            target: target.clone()
        })
    );
    let TypedCallResult::Answered { reply } = reader
        .call_central::<WakeCommandRpc>(
            org.clone(),
            wake_send_call(sender, target, due, key + 2)?,
            key + 3,
        )
        .await?
    else {
        return Err("old Mac wake not answered".into());
    };
    let WakeResult::Failed(wake_error) = WakeCommandRpc::take_reply(reply)
        .ok_or("wake reply")?
        .body
        .result
    else {
        return Err("old Mac wake should have failed".into());
    };
    assert_eq!(wake_error.code, WakeErrorCode::RecipientSessionMissing);

    let TypedCallResult::Answered { reply } = reader
        .call_central::<ScheduleCommandRpc>(
            org.clone(),
            schedule_create_call(sender, target, due, key + 4)?,
            key + 5,
        )
        .await?
    else {
        return Err("old Mac schedule not answered".into());
    };
    let ScheduleResult::Failed(schedule_error) = ScheduleCommandRpc::take_reply(reply)
        .ok_or("schedule reply")?
        .body
        .result
    else {
        return Err("old Mac schedule should have failed".into());
    };
    assert_eq!(schedule_error.code, ScheduleErrorCode::InvalidField);
    assert_eq!(
        schedule_error.class,
        ScheduleErrorClass::InvalidRequest {
            field: ScheduleFieldName::Target
        }
    );
    Ok(())
}

async fn check_closed_refusals_new(
    socket: &mut WebSocket,
    org: &OrganizationId,
    sender: &BoundSession,
    target: &SessionRef,
    now: Timestamp,
    due: Timestamp,
    key: u32,
) -> Result<()> {
    assert_eq!(
        send_direct_mail(socket, sender, target, "closed mail new", now, key).await?,
        CentralMailResult::Refused(CentralMailRefusal::RecipientSessionClosed {
            target: target.clone()
        })
    );
    let TypedCallResult::Answered { reply } = call_central::<WakeCommandRpc>(
        socket,
        org.clone(),
        wake_send_call(sender, target, due, key + 2)?,
        key + 3,
    )
    .await?
    else {
        return Err("new Mac wake not answered".into());
    };
    let WakeResult::Failed(wake_error) = WakeCommandRpc::take_reply(reply)
        .ok_or("wake reply")?
        .body
        .result
    else {
        return Err("new Mac wake should have failed".into());
    };
    assert_eq!(wake_error.code, WakeErrorCode::RecipientSessionClosed);

    let TypedCallResult::Answered { reply } = call_central::<ScheduleCommandRpc>(
        socket,
        org.clone(),
        schedule_create_call(sender, target, due, key + 4)?,
        key + 5,
    )
    .await?
    else {
        return Err("new Mac schedule not answered".into());
    };
    let ScheduleResult::Failed(schedule_error) = ScheduleCommandRpc::take_reply(reply)
        .ok_or("schedule reply")?
        .body
        .result
    else {
        return Err("new Mac schedule should have failed".into());
    };
    assert_eq!(
        schedule_error.code,
        ScheduleErrorCode::RecipientSessionClosed
    );
    Ok(())
}
