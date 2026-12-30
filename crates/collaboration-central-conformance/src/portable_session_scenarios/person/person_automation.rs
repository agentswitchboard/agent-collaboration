//! Organization owners maintain another session's schedule and recover retired
//! deliveries over the same person socket used in production.
use super::{
    BoundSession, PortableSessionFixture, advance_keeping_links_alive, call_central,
    install_owner_and_member_floors, member_with_fresh_2fa,
    owner_membership_fencing::add_second_manager, owner_with_fresh_2fa, receive_delivery,
    register_ordinary, send_receipt, utc, uuid_key,
};
use crate::{ConformanceResult as Result, session_link_scenarios::answer};
use central_link_protocol::{
    CentralLinkRpc, LinkCallRefusal, ReceiptKind, ReceiptResult, TypedCallResult,
    person_link_rpc::{
        PersonDisableScheduleRpc, PersonDiscardWakeDeliveryRpc, PersonEnableScheduleRpc,
        PersonListRetiredWakes, PersonListRetiredWakesRpc, PersonListSchedules,
        PersonListSchedulesRpc, PersonRetryWakeDeliveryRpc, PersonScheduleChange,
        PersonWakeDeliveryChange,
    },
    schedule_rpc::{ScheduleCommandRpc, ScheduleSessionCall},
    wake_rpc::{WakeCommandRpc, WakeSessionCall},
};
use fleet_identity_protocol::OrganizationId;
use reqwest_websocket::WebSocket;
use serde_json::json;
use workspace_model::{
    central_mail::MessageRefusal,
    s4a_wake_wire::{WakeAnswer, WakeResult},
    s4b_schedule_wire::{ScheduleAnswer, ScheduleLifecycleState, ScheduleResult},
};

async fn exchange<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    org: &OrganizationId,
    request: R::Request,
    key: u32,
) -> Result<R::Reply> {
    answer::<R>(
        call_central::<R>(socket, org.clone(), request, key).await?,
        org,
    )
}

async fn denied<R: CentralLinkRpc<Target = OrganizationId>>(
    socket: &mut WebSocket,
    org: &OrganizationId,
    request: R::Request,
    key: u32,
) -> Result<()> {
    assert_eq!(
        call_central::<R>(socket, org.clone(), request, key).await?,
        TypedCallResult::Refused {
            reason: LinkCallRefusal::NotPermitted
        }
    );
    Ok(())
}

async fn exercise_schedule(
    org: &OrganizationId,
    creator: &BoundSession,
    machine: &mut WebSocket,
    owner: &mut WebSocket,
    member: &mut WebSocket,
    due: i64,
) -> Result<()> {
    let receipt = exchange::<ScheduleCommandRpc>(
        machine,
        org,
        ScheduleSessionCall {
            session_id: creator.central_session_id.clone(),
            secret: creator.secret.clone(),
            input: serde_json::from_value(json!({
                "kind": "create", "operationId": uuid_key(0xd5010), "target": creator.address,
                "threadOwnership":"existingSession", "timing":{"kind":"at","at":utc(due)?},
                "endsAt":{"kind":"none"}, "instruction":"schedule fixture","runTimeoutSeconds":3600,
            }))?,
        },
        0xd5011,
    )
    .await?;
    let ScheduleResult::Answered(ScheduleAnswer::Created { schedule, .. }) = receipt.result else {
        return Err(format!("failed to create schedule: {receipt:?}").into());
    };
    let schedule_id = schedule.schedule_id().clone();
    let list = PersonListSchedules {
        limit: 1.try_into()?,
        after_schedule_id: None,
    };
    denied::<PersonListSchedulesRpc>(machine, org, list.clone(), 0xd5012).await?;
    denied::<PersonListSchedulesRpc>(member, org, list.clone(), 0xd5013).await?;
    let disable = PersonScheduleChange {
        operation_id: uuid_key(0xd5014).try_into()?,
        schedule_id: schedule_id.clone(),
    };
    let enable = PersonScheduleChange {
        operation_id: uuid_key(0xd5015).try_into()?,
        schedule_id: schedule_id.clone(),
    };
    denied::<PersonDisableScheduleRpc>(member, org, disable.clone(), 0xd5016).await?;
    denied::<PersonEnableScheduleRpc>(member, org, enable.clone(), 0xd5017).await?;
    let disabled =
        exchange::<PersonDisableScheduleRpc>(owner, org, disable.clone(), 0xd5018).await?;
    assert!(
        matches!(&disabled.result,ScheduleResult::Answered(ScheduleAnswer::Disabled {operation_id,schedule}) if operation_id==&disable.operation_id && schedule.schedule_id()==&schedule_id)
    );
    for (key, state) in [
        (0xd5019, ScheduleLifecycleState::Disabled),
        (0xd5020, ScheduleLifecycleState::Active),
    ] {
        if state == ScheduleLifecycleState::Active {
            let enabled =
                exchange::<PersonEnableScheduleRpc>(owner, org, enable.clone(), 0xd5021).await?;
            assert!(
                matches!(enabled.result,ScheduleResult::Answered(ScheduleAnswer::Enabled {operation_id,schedule}) if operation_id==enable.operation_id && schedule.schedule_id()==&schedule_id)
            );
            // A replay after Enable returns the original receipt and leaves the newer state alone.
            assert_eq!(
                exchange::<PersonDisableScheduleRpc>(owner, org, disable.clone(), 0xd5022).await?,
                disabled
            );
        }
        let result = exchange::<PersonListSchedulesRpc>(owner, org, list.clone(), key).await?;
        let ScheduleResult::Answered(ScheduleAnswer::Listed {
            schedules,
            next_after_schedule_id: None,
            ..
        }) = result.result
        else {
            return Err(format!("expected schedule page, got {result:?}").into());
        };
        assert!(
            matches!(schedules.as_slice(),[only] if only.schedule_id()==&schedule_id && only.state()==state)
        );
    }
    Ok(())
}

async fn retire_two_wakes(
    fixture: &impl PortableSessionFixture,
    machine: &mut WebSocket,
    targets: &[BoundSession; 2],
    due: i64,
) -> Result<()> {
    let org = fixture.organization_id()?;
    for (target, key) in targets.iter().zip([0xd5030, 0xd5032]) {
        let result = exchange::<WakeCommandRpc>(
            machine,
            &org,
            WakeSessionCall {
                session_id: target.central_session_id.clone(),
                secret: target.secret.clone(),
                input: serde_json::from_value(json!({
                    "kind":"send","operationId":uuid_key(key),"target":target.address,
                    "timing":{"kind":"at","at":utc(due)?},"expiry":{"kind":"none"},
                    "text":"wake fixture","deliveryMode":"auto","onExisting":"refuse",
                }))?,
            },
            key + 1,
        )
        .await?;
        assert!(matches!(
            result.result,
            WakeResult::Answered(WakeAnswer::Created { .. })
        ));
    }
    let host = fixture.machine_a()?;
    for (key, time) in [(0xd5040, due), (0xd5050, due + 300)] {
        advance_keeping_links_alive(fixture, time, &mut [(&host, machine)]).await?;
        fixture.observe_due_alarm().await?;
        let first = receive_delivery(machine).await?;
        let second = receive_delivery(machine).await?;
        assert_ne!(first.0.message_id(), second.0.message_id());
        for ((message, generation), n) in [first, second].into_iter().zip([key, key + 2]) {
            let id = message.message_id();
            assert_eq!(
                send_receipt(
                    machine,
                    id,
                    ReceiptKind::Delivered {
                        arrived_at: utc(time)?
                    },
                    generation,
                    n
                )
                .await?,
                ReceiptResult::Recorded
            );
            assert_eq!(
                send_receipt(
                    machine,
                    id,
                    ReceiptKind::Refused {
                        reason: MessageRefusal::CannotSteer
                    },
                    generation,
                    n + 1
                )
                .await?,
                ReceiptResult::Recorded
            );
        }
    }
    Ok(())
}

async fn recover_retired(
    org: &OrganizationId,
    owner: &mut WebSocket,
    member: &mut WebSocket,
) -> Result<workspace_ids::WakeId> {
    let list = PersonListRetiredWakes {
        limit: 1.try_into()?,
        after_delivery_id: None,
    };
    denied::<PersonListRetiredWakesRpc>(member, org, list.clone(), 0xd5060).await?;
    let page = exchange::<PersonListRetiredWakesRpc>(owner, org, list.clone(), 0xd5061).await?;
    assert_eq!(page.unreadable_records, 0);
    let [first] = page.deliveries.as_slice() else {
        return Err(format!("missing first delivery: {page:?}").into());
    };
    assert_eq!(
        page.next_after_delivery_id.as_ref(),
        Some(&first.delivery_id)
    );
    let second_page = exchange::<PersonListRetiredWakesRpc>(
        owner,
        org,
        PersonListRetiredWakes {
            after_delivery_id: page.next_after_delivery_id.clone(),
            ..list.clone()
        },
        0xd5062,
    )
    .await?;
    let [second] = second_page.deliveries.as_slice() else {
        return Err(format!("missing second delivery: {second_page:?}").into());
    };
    assert!(second.delivery_id > first.delivery_id && second_page.next_after_delivery_id.is_none());
    let discard = PersonWakeDeliveryChange {
        operation_id: uuid_key(0xd5063).try_into()?,
        delivery_id: first.delivery_id.clone(),
    };
    let retry = PersonWakeDeliveryChange {
        operation_id: uuid_key(0xd5064).try_into()?,
        delivery_id: second.delivery_id.clone(),
    };
    denied::<PersonDiscardWakeDeliveryRpc>(member, org, discard.clone(), 0xd5065).await?;
    denied::<PersonRetryWakeDeliveryRpc>(member, org, retry.clone(), 0xd5066).await?;
    let discarded =
        exchange::<PersonDiscardWakeDeliveryRpc>(owner, org, discard.clone(), 0xd5067).await?;
    assert_eq!(
        discarded.result,
        WakeResult::Answered(WakeAnswer::RetiredDeliveryDiscarded {
            operation_id: discard.operation_id,
            delivery_id: discard.delivery_id
        })
    );
    let scheduled =
        exchange::<PersonRetryWakeDeliveryRpc>(owner, org, retry.clone(), 0xd5068).await?;
    assert_eq!(
        scheduled.result,
        WakeResult::Answered(WakeAnswer::DeliveryRetryScheduled {
            operation_id: retry.operation_id.clone(),
            delivery_id: retry.delivery_id.clone()
        })
    );
    assert_eq!(
        exchange::<PersonRetryWakeDeliveryRpc>(owner, org, retry, 0xd5069).await?,
        scheduled
    );
    let empty = exchange::<PersonListRetiredWakesRpc>(owner, org, list, 0xd5070).await?;
    assert!(empty.deliveries.is_empty() && empty.next_after_delivery_id.is_none());
    Ok(second.wake_id.clone())
}

pub async fn run_person_automation(fixture: &impl PortableSessionFixture) -> Result<()> {
    let org = fixture.organization_id()?;
    let ws = fixture.workspace_id()?;
    install_owner_and_member_floors(fixture, 1, 1).await?;
    let host = fixture.machine_a()?;
    let mut machine = fixture.connect_machine(&host.bearer, &[]).await?;
    let a = register_ordinary(&mut machine, &org, &ws, &host, "first-automation", 0xd5001).await?;
    let b = register_ordinary(&mut machine, &org, &ws, &host, "second-automation", 0xd5002).await?;
    let due = (fixture.now_seconds().div_euclid(300) + 2) * 300;
    retire_two_wakes(fixture, &mut machine, &[a.clone(), b], due).await?;
    let mut owner = fixture
        .connect_person(
            &owner_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    add_second_manager(fixture, &mut owner, 0xd5003, 0xd5004).await?;
    let mut member = fixture
        .connect_person(
            &member_with_fresh_2fa(&org, fixture.now_seconds())?,
            300,
            600,
        )
        .await?;
    exercise_schedule(&org, &a, &mut machine, &mut owner, &mut member, due + 900).await?;
    let expected = recover_retired(&org, &mut owner, &mut member).await?;
    let (delivery, _) = receive_delivery(&mut machine).await?;
    let central_link_protocol::DeliveryMessage::System(record) = *delivery else {
        return Err("expected a retried system message".into());
    };
    let workspace_model::central_mail::MessageBody::Wake { wake_id, .. } = record.body else {
        return Err("expected the retried wake".into());
    };
    assert_eq!(wake_id, expected);
    Ok(())
}
