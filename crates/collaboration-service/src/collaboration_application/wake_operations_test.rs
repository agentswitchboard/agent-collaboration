#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use router_clock::ClockNow as _;
use router_clock::ManualClock;
use std::{future::ready, sync::Mutex};
use switchboard_coordination_ports::{
    message_tools::{MessageOperationFuture, SessionRef},
    wake_tools::{FirstFireWait, WakeOperationFuture},
};

const MACHINE: &str = "019a0000-0000-7000-8000-000000000001";
const WAKE: &str = "019a0000-0000-7000-8000-000000000002";
const OPERATION: &str = "019a0000-0000-7000-8000-000000000003";

#[derive(Default)]
struct WakeFixture {
    admitted: Mutex<Vec<Option<SessionId>>>,
    commands: Mutex<Vec<WakeOperation>>,
    waits: Mutex<Vec<FirstFireWait>>,
    offline: bool,
}

impl MessageCallerAdmission for WakeFixture {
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

impl WakeCoordinationPort for WakeFixture {
    fn check_available(&self) -> Result<(), WakeToolRefusal> {
        if self.offline {
            Err(WakeToolRefusal::NoCentralLink)
        } else {
            Ok(())
        }
    }
    fn run<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        operation: WakeOperation,
    ) -> WakeOperationFuture<'call, WakeAnswer> {
        self.commands.lock().unwrap().push(operation);
        Box::pin(ready(Err(WakeToolRefusal::TransportUnavailable)))
    }
    fn wait_first_fire<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        wait: FirstFireWait,
    ) -> WakeOperationFuture<'call, FirstFireAnswer> {
        self.waits.lock().unwrap().push(wait);
        Box::pin(ready(Ok(FirstFireAnswer::Paused {})))
    }
}

#[tokio::test]
async fn availability_is_checked_before_local_admission() {
    let fixture = Arc::new(WakeFixture {
        offline: true,
        ..WakeFixture::default()
    });
    let clock = Arc::new(ManualClock::new("2026-11-23T02:00:00Z".parse().unwrap()));
    let operations = WakeOperations::new(fixture.clone(), fixture.clone(), clock);

    assert_eq!(
        operations
            .admit_caller(Some("agent".parse().unwrap()))
            .await,
        Err(WakeToolRefusal::NoCentralLink)
    );
    assert!(fixture.admitted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn writes_keep_supplied_ids_and_mint_missing_ids_and_waits_from_the_injected_clock() {
    let fixture = Arc::new(WakeFixture::default());
    let clock = Arc::new(ManualClock::new("2026-11-23T02:00:00Z".parse().unwrap()));
    let operations = WakeOperations::new(fixture.clone(), fixture.clone(), clock.clone());
    let report = Some("agent".parse().unwrap());
    let caller = operations.admit_caller(report.clone()).await.unwrap();
    assert_eq!(*fixture.admitted.lock().unwrap(), [report]);
    let wake_id = WAKE.parse().unwrap();
    let saved = OPERATION.to_owned().try_into().unwrap();
    let request = WakeLifecycleArguments {
        caller_session_id: None,
        operation_id: Some(saved),
        wake_id,
        expected_change_id: None,
    };
    let result = operations.pause(&caller, request.clone()).await;
    assert_eq!(result, Err(WakeToolRefusal::TransportUnavailable));
    assert_eq!(
        operations
            .resume(
                &caller,
                WakeLifecycleArguments {
                    operation_id: None,
                    ..request.clone()
                }
            )
            .await,
        result
    );
    assert_eq!(
        operations
            .wait_first_fire(
                &caller,
                WakeWaitFirstFireArguments {
                    caller_session_id: None,
                    wake_id: request.wake_id.clone(),
                    timeout_seconds: Default::default(),
                    cursor: None,
                }
            )
            .await,
        Ok(FirstFireAnswer::Paused {})
    );

    let commands = fixture.commands.lock().unwrap();
    let [
        WakeOperation::Pause {
            operation_id: supplied,
            ..
        },
        WakeOperation::Resume {
            operation_id: minted,
            ..
        },
    ] = commands.as_slice()
    else {
        panic!("expected one pause and one resume: {commands:?}");
    };
    assert_eq!(supplied.as_str(), OPERATION);
    let waits = fixture.waits.lock().unwrap();
    let wait = waits.first().unwrap();
    for id in [minted, &wait.wait_id] {
        let uuid = uuid::Uuid::parse_str(id.as_str()).unwrap();
        assert_eq!(uuid.get_version_num(), 7);
        assert_eq!(
            uuid.as_u128() >> 80,
            u128::try_from(clock.utc_now().timestamp_millis()).unwrap()
        );
    }
    assert_ne!(minted, &wait.wait_id);
}
