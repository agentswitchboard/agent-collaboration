use super::{
    DeliveryId, PersonListRetiredWakes, PersonListSchedules, PersonRetiredWakesPage,
    PersonScheduleChange, PersonWakeDeliveryChange, Reason, WakeDeliveryState, WakeDeliveryView,
};
use serde_json::json;

fn id(number: u16) -> DeliveryId {
    format!("019f0000-0000-7000-8000-{number:012x}")
        .try_into()
        .unwrap()
}

#[test]
fn owner_calls_accept_only_named_arguments_and_never_a_caller_claim() {
    let operation_id = id(1);
    let schedule_id = id(2);
    let delivery_id = id(3);
    let schedule = json!({"operationId":operation_id,"scheduleId":schedule_id});
    let wake = json!({"operationId":operation_id,"deliveryId":delivery_id});
    let change: PersonScheduleChange = serde_json::from_value(schedule.clone()).unwrap();
    let recovery: PersonWakeDeliveryChange = serde_json::from_value(wake.clone()).unwrap();
    assert_eq!(serde_json::to_value(change).unwrap(), schedule);
    assert_eq!(serde_json::to_value(recovery).unwrap(), wake);
    for key in ["caller", "personId", "owner"] {
        let mut invalid = schedule.clone();
        invalid[key] = json!(operation_id);
        assert!(serde_json::from_value::<PersonScheduleChange>(invalid).is_err());
        let mut invalid = wake.clone();
        invalid[key] = json!(operation_id);
        assert!(serde_json::from_value::<PersonWakeDeliveryChange>(invalid).is_err());
    }
    assert!(
        serde_json::from_value::<PersonScheduleChange>(json!([operation_id, schedule_id])).is_err()
    );
    assert!(
        serde_json::from_value::<PersonWakeDeliveryChange>(json!([operation_id, delivery_id]))
            .is_err()
    );
    for request in [
        json!({"limit":0}),
        json!({"limit":101}),
        json!({"caller":"owner"}),
        json!([1, null]),
    ] {
        assert!(serde_json::from_value::<PersonListSchedules>(request.clone()).is_err());
        assert!(serde_json::from_value::<PersonListRetiredWakes>(request).is_err());
    }
}

fn retired(number: u16) -> WakeDeliveryView {
    WakeDeliveryView {
        delivery_id: id(number),
        wake_id: id(10).as_str().parse().unwrap(),
        occurrence_id: id(11).as_str().to_owned().try_into().unwrap(),
        covered_through_at: "2026-12-29T12:00:00Z".parse().unwrap(),
        state: WakeDeliveryState::NotDelivered,
        failure_reason: Some(Reason::MachineNotConnected),
    }
}

#[test]
fn retired_page_cannot_skip_a_delivery_or_show_a_final_failure_as_recoverable() {
    let request = PersonListRetiredWakes {
        limit: 2.try_into().unwrap(),
        after_delivery_id: Some(id(1)),
    };
    let mut page = PersonRetiredWakesPage {
        deliveries: vec![retired(2), retired(3)],
        next_after_delivery_id: Some(id(3)),
        unreadable_records: 1,
    };
    assert!(page.answers(&request));
    page.next_after_delivery_id = Some(id(4));
    assert!(!page.answers(&request));
    page.next_after_delivery_id = None;
    for rows in [
        vec![retired(1)],
        vec![retired(3), retired(2)],
        vec![retired(2), retired(2)],
        vec![retired(2), retired(3), retired(4)],
        vec![WakeDeliveryView {
            failure_reason: Some(Reason::Discarded),
            ..retired(2)
        }],
        vec![WakeDeliveryView {
            state: WakeDeliveryState::Accepted,
            ..retired(2)
        }],
    ] {
        page.deliveries = rows;
        assert!(!page.answers(&request));
    }
}
