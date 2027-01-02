#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use router_clock::ClockNow as _;
use router_clock::ManualClock;
use std::{future::ready, sync::Mutex};
use switchboard_coordination_ports::{
    message_tools::{MessageOperationFuture, SessionRef},
    schedule_tools::ScheduleOperationFuture,
};

const MACHINE: &str = "019a0000-0000-7000-8000-000000000001";
const SCHEDULE: &str = "019a0000-0000-7000-8000-000000000002";
const OPERATION: &str = "019a0000-0000-7000-8000-000000000003";

#[derive(Default)]
struct ScheduleFixture {
    admitted: Mutex<Vec<Option<SessionId>>>,
    commands: Mutex<Vec<ScheduleOperation>>,
    offline: bool,
}

impl MessageCallerAdmission for ScheduleFixture {
    fn admit(
        &self,
        reported: Option<SessionId>,
    ) -> MessageOperationFuture<'_, AdmittedLocalSession> {
        self.admitted.lock().unwrap().push(reported.clone());
        let session_id = reported.unwrap();
        Box::pin(ready(Ok(
            AdmittedLocalSession::admitted_by_local_session_directory(SessionRef {
                machine_id: MACHINE.parse().unwrap(),
                session_id,
            }),
        )))
    }
}

impl ScheduleCoordinationPort for ScheduleFixture {
    fn check_available(&self) -> Result<(), ScheduleToolRefusal> {
        if self.offline {
            Err(ScheduleToolRefusal::NoCentralLink)
        } else {
            Ok(())
        }
    }
    fn run<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        operation: ScheduleOperation,
    ) -> ScheduleOperationFuture<'call, ScheduleAnswer> {
        self.commands.lock().unwrap().push(operation);
        Box::pin(ready(Err(ScheduleToolRefusal::TransportUnavailable)))
    }
}

#[tokio::test]
async fn availability_is_checked_before_local_admission() {
    let fixture = Arc::new(ScheduleFixture {
        offline: true,
        ..ScheduleFixture::default()
    });
    let clock = Arc::new(ManualClock::new("2026-11-23T02:00:00Z".parse().unwrap()));
    let operations = ScheduleOperations::new(fixture.clone(), fixture.clone(), clock);

    assert_eq!(
        operations
            .admit_caller(Some("agent".parse().unwrap()))
            .await,
        Err(ScheduleToolRefusal::NoCentralLink)
    );
    assert!(fixture.admitted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn writes_keep_supplied_ids_and_mint_missing_ids_from_the_injected_clock() {
    let fixture = Arc::new(ScheduleFixture::default());
    let clock = Arc::new(ManualClock::new("2026-11-23T02:00:00Z".parse().unwrap()));
    let operations = ScheduleOperations::new(fixture.clone(), fixture.clone(), clock.clone());
    let report = Some("agent".parse().unwrap());
    let caller = operations.admit_caller(report.clone()).await.unwrap();
    assert_eq!(*fixture.admitted.lock().unwrap(), [report]);
    let schedule_id = SCHEDULE.parse().unwrap();
    let saved = OPERATION.to_owned().try_into().unwrap();
    let request = ScheduleChangeArguments {
        caller_session_id: None,
        operation_id: Some(saved),
        schedule_id,
    };
    let result = operations.disable(&caller, request.clone()).await;
    assert_eq!(result, Err(ScheduleToolRefusal::TransportUnavailable));
    assert_eq!(
        operations
            .enable(
                &caller,
                ScheduleChangeArguments {
                    operation_id: None,
                    ..request.clone()
                }
            )
            .await,
        result
    );
    let commands = fixture.commands.lock().unwrap();
    let [
        ScheduleOperation::Disable {
            operation_id: supplied,
            ..
        },
        ScheduleOperation::Enable {
            operation_id: minted,
            ..
        },
    ] = commands.as_slice()
    else {
        panic!("expected one disable and one enable: {commands:?}");
    };
    assert_eq!(supplied.as_str(), OPERATION);
    let uuid = uuid::Uuid::parse_str(minted.as_str()).unwrap();
    assert_eq!(uuid.get_version_num(), 7);
    assert_eq!(
        uuid.as_u128() >> 80,
        u128::try_from(clock.utc_now().timestamp_millis()).unwrap()
    );
}
