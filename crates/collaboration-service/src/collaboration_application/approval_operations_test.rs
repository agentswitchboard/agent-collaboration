#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]

use super::*;
use router_clock::ClockNow as _;
use router_clock::ManualClock;
use std::{future::ready, sync::Mutex};
use switchboard_coordination_ports::{
    approval_tools::{
        ApprovalDecideCall, ApprovalOperationFuture, ApprovalPassOnCall, ApprovalRequestId,
    },
    message_tools::{MessageOperationFuture, SessionRef},
};

const MACHINE: &str = "019a0000-0000-7000-8000-000000000001";
const REQUEST: &str = "019a0000-0000-7000-8000-000000000002";
const OPERATION: &str = "019a0000-0000-7000-8000-000000000003";

#[derive(Default)]
struct ApprovalFixture {
    admitted: Mutex<Vec<Option<SessionId>>>,
    writes: Mutex<Vec<ApprovalOperationId>>,
    offline: bool,
}

impl MessageCallerAdmission for ApprovalFixture {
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

impl ApprovalCoordinationPort for ApprovalFixture {
    fn check_available(&self) -> Result<(), ApprovalToolRefusal> {
        if self.offline {
            Err(ApprovalToolRefusal::NoCentralLink)
        } else {
            Ok(())
        }
    }

    fn list<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        _: Option<ApprovalRequestId>,
    ) -> ApprovalOperationFuture<'call, ListApprovalsForSessionReply> {
        Box::pin(ready(Err(ApprovalToolRefusal::TransportUnavailable)))
    }

    fn read<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        _: ApprovalRequestId,
    ) -> ApprovalOperationFuture<'call, ReadApprovalForSessionReply> {
        Box::pin(ready(Err(ApprovalToolRefusal::TransportUnavailable)))
    }

    fn decide<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        call: ApprovalDecideCall,
    ) -> ApprovalOperationFuture<'call, DecideApprovalAsSessionReply> {
        self.writes.lock().unwrap().push(call.operation_id);
        Box::pin(ready(Err(ApprovalToolRefusal::TransportUnavailable)))
    }

    fn pass_on<'call>(
        &'call self,
        _: &'call AdmittedLocalSession,
        call: ApprovalPassOnCall,
    ) -> ApprovalOperationFuture<'call, PassOnApprovalReply> {
        self.writes.lock().unwrap().push(call.operation_id);
        Box::pin(ready(Err(ApprovalToolRefusal::TransportUnavailable)))
    }
}

#[tokio::test]
async fn availability_is_checked_before_local_admission() {
    let fixture = Arc::new(ApprovalFixture {
        offline: true,
        ..ApprovalFixture::default()
    });
    let clock = Arc::new(ManualClock::new("2026-12-05T02:00:00Z".parse().unwrap()));
    let operations = ApprovalOperations::new(fixture.clone(), fixture.clone(), clock);

    assert_eq!(
        operations
            .admit_caller(Some("agent".parse().unwrap()))
            .await,
        Err(ApprovalToolRefusal::NoCentralLink)
    );
    assert!(fixture.admitted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn an_unwired_router_refuses_without_a_link() {
    let operations = ApprovalOperations::default();
    assert_eq!(
        operations.admit_caller(None).await,
        Err(ApprovalToolRefusal::NoCentralLink)
    );
}

#[tokio::test]
async fn writes_keep_supplied_ids_and_mint_missing_ids_from_the_injected_clock() {
    // Arrange
    let fixture = Arc::new(ApprovalFixture::default());
    let clock = Arc::new(ManualClock::new("2026-12-05T02:00:00Z".parse().unwrap()));
    let operations = ApprovalOperations::new(fixture.clone(), fixture.clone(), clock.clone());
    let caller = operations
        .admit_caller(Some("agent".parse().unwrap()))
        .await
        .unwrap();
    let decide = ApprovalDecideArguments {
        caller_session_id: None,
        request_id: REQUEST.parse().unwrap(),
        answer: serde_json::from_value(serde_json::json!({"kind": "approval", "optionId": 1}))
            .unwrap(),
        operation_id: Some(OPERATION.parse().unwrap()),
    };
    let pass_on = ApprovalPassOnArguments {
        caller_session_id: None,
        request_id: REQUEST.parse().unwrap(),
        operation_id: None,
    };

    // Act
    let _ = operations.decide(&caller, decide).await;
    let _ = operations.pass_on(&caller, pass_on).await;

    // Assert
    let writes = fixture.writes.lock().unwrap();
    let [supplied, minted] = writes.as_slice() else {
        panic!("expected two writes: {writes:?}");
    };
    assert_eq!(supplied.as_str(), OPERATION);
    let uuid = uuid::Uuid::parse_str(minted.as_str()).unwrap();
    assert_eq!(uuid.get_version_num(), 7);
    assert_eq!(
        uuid.as_u128() >> 80,
        u128::try_from(clock.utc_now().timestamp_millis()).unwrap()
    );
}
