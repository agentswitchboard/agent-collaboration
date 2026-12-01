use super::FreshWakeCommand;
use workspace_ids::SessionRef;
use workspace_model::{
    PostText, Timestamp,
    central_mail::{CentralMailRefusal, TimingRequirement},
};

#[test]
fn fresh_wake_construction_requires_a_due_time_after_admission() {
    let target = SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        session_id: "test-session".to_owned().try_into().unwrap(),
    };
    let body = PostText::try_from("wake".to_owned()).unwrap();
    let due_at: Timestamp = "2026-11-23T10:05:00Z".parse().unwrap();

    for admitted_at in [due_at, "2026-11-23T10:05:01Z".parse().unwrap()] {
        assert_eq!(
            FreshWakeCommand::new(&target, due_at, &body, admitted_at).unwrap_err(),
            CentralMailRefusal::TimingViolation {
                field: "dueAt".to_owned(),
                requirement: TimingRequirement::FutureTime,
            }
        );
    }
    let admitted_at = "2026-11-23T10:04:59Z".parse().unwrap();
    assert!(FreshWakeCommand::new(&target, due_at, &body, admitted_at).is_ok());
}

/// The supported range ends at 2262-04-11T23:47:16.854Z, so the last fired
/// wake with a storable 24-hour delivery deadline (a five-minute mark) is due
/// at 2262-04-10T23:45Z. Fleet-mail's deadline test pins the same instants.
#[test]
fn admission_reserves_the_fired_wakes_24_hour_delivery_deadline() {
    let target = SessionRef {
        machine_id: "019f0000-0000-7000-8000-000000000001".parse().unwrap(),
        session_id: "test-session".to_owned().try_into().unwrap(),
    };
    let body = PostText::try_from("wake".to_owned()).unwrap();
    let admitted_at: Timestamp = "2262-04-04T11:45:00Z".parse().unwrap();
    let out_of_range = CentralMailRefusal::TimeOutOfRange {
        field: "dueAt".to_owned(),
    };

    // Inside the seven-day window and the supported range, but its deadline is not.
    for due_at in ["2262-04-11T11:45:00Z", "2262-04-10T23:50:00Z"] {
        assert_eq!(
            FreshWakeCommand::new(&target, due_at.parse().unwrap(), &body, admitted_at)
                .unwrap_err(),
            out_of_range,
            "{due_at}"
        );
    }
    let latest: Timestamp = "2262-04-10T23:45:00Z".parse().unwrap();
    assert!(FreshWakeCommand::new(&target, latest, &body, admitted_at).is_ok());
    assert_eq!(
        super::fired_delivery_deadline(latest),
        Some("2262-04-11T23:45:00Z".parse().unwrap())
    );
}
