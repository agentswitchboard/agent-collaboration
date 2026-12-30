use super::*;
use central_link_protocol::{
    CentralCall, WorkLinkEnrollment,
    wake_rpc::{SessionSecret, WakeSessionCall},
};
use futures_util::FutureExt;
use router_clock::ClockNow as _;
use router_clock::ManualClock;
use std::time::Duration;

#[tokio::test]
async fn unknown_call_suppresses_both_new_requests_only_on_that_connection() {
    let clock = Arc::new(ManualClock::new("2030-01-01T00:00:00Z".parse().unwrap()));
    let enrollment = WorkLinkEnrollment {
        machine_id: "019f0000-0000-7000-8000-000000000002".parse().unwrap(),
        organization_id: "019f0000-0000-7000-8000-000000000001"
            .to_owned()
            .try_into()
            .unwrap(),
        enrollment_id: "019f0000-0000-7000-8000-000000000010"
            .to_owned()
            .try_into()
            .unwrap(),
    };
    let calls = CentralCallHandle::default();
    let first = calls
        .open_fresh_link_for_test(clock.clone(), enrollment.clone())
        .unwrap();
    let link = MessageWaitLink::new(calls.clone(), None, clock.clone());
    let deadline = clock.monotonic_now().after(Duration::from_secs(5));
    let request = WakeSessionCall {
        session_id: "019f0000-0000-7000-8000-000000000003".parse().unwrap(),
        secret: SessionSecret::from_bytes(&[7; 32]),
        input: "019f0000-0000-7000-8000-000000000004".parse().unwrap(),
    };
    let mut pending = std::pin::pin!(link.call::<MessageStatusDetailRpc>(
        calls.registered_work_link().unwrap(),
        request.clone(),
        deadline
    ));
    assert!(pending.as_mut().now_or_never().is_none());
    assert!(matches!(
        calls.refuse_unknown_call_for_test(&first, clock.clone()),
        Some(CentralCall::MessageStatusDetail(_))
    ));
    assert_eq!(pending.await, Err(DetailFailure::Unsupported));
    assert_eq!(calls.registered_work_link().unwrap().connection(), &first);
    assert_eq!(
        link.call::<MessageStatusDetailRpc>(
            calls.registered_work_link().unwrap(),
            request.clone(),
            deadline
        )
        .now_or_never(),
        Some(Err(DetailFailure::Unsupported))
    );
    assert_eq!(
        link.report(ReportMessageWaits::new(vec![]).unwrap(), deadline)
            .now_or_never(),
        Some(false)
    );

    calls.retire_for_test(&first);
    let next = calls
        .open_fresh_link_for_test(clock.clone(), enrollment)
        .unwrap();
    let mut retry = std::pin::pin!(link.call::<MessageStatusDetailRpc>(
        calls.registered_work_link().unwrap(),
        request,
        deadline
    ));
    assert!(retry.as_mut().now_or_never().is_none());
    assert!(calls.refuse_unknown_call_for_test(&next, clock).is_some());
    assert_eq!(retry.await, Err(DetailFailure::Unsupported));
}
