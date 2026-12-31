use super::super::CustodyEventLog;
use switchboard_message_custody::custody_task::{CustodyEventSink, CustodyTaskEvent};
use switchboard_message_custody::{
    custody_link::CustodyLinkError,
    custody_operator::CustodyOperatorEvent,
    outbox_dispatch::{BatchDispatchError, FlushReport},
};

#[test]
fn custody_logs_safe_failure_details_without_raw_record_keys() {
    let events = tempfile::NamedTempFile::new().unwrap();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .without_time()
        .with_ansi(false)
        .with_writer(events.reopen().unwrap())
        .finish();
    let _guard = tracing::subscriber::set_default(subscriber);
    CustodyEventLog.record_event(CustodyTaskEvent::Failed(CustodyLinkError::TaskClosed));
    CustodyEventLog.record_event(CustodyTaskEvent::Operator(
        CustodyOperatorEvent::CorruptOutboxPoint {
            request_id: "raw-record-canary".to_owned(),
            field: "outcome",
        },
    ));
    CustodyEventLog.record_event(CustodyTaskEvent::Flush(FlushReport {
        issues: vec![BatchDispatchError::OversizeClaim],
        ..Default::default()
    }));
    let log = std::fs::read_to_string(events.path()).unwrap();
    assert!(log.contains("ERROR") && log.contains("error=the custody task closed"));
    assert!(log.contains("corrupt_outbox_point") && log.contains("outcome"));
    assert!(log.contains("issue=a stored write does not fit") && log.contains("count=1"));
    assert!(!log.contains("raw-record-canary"));
}
