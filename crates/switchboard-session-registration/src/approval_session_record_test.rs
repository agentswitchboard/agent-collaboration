use std::sync::{Arc, OnceLock};

use collaboration_protocol::{EndpointId, EndpointRef, SessionId, SessionRef, UuidIdentity};
use switchboard_approval_custody::ApprovalSessionRecordPort;

use super::ApprovalSessionRecord;

#[test]
fn empty_registrar_slot_returns_none_with_no_stand_in() {
    let slot = Arc::new(OnceLock::new());
    let record = ApprovalSessionRecord::new(Arc::downgrade(&slot));
    let target = SessionRef {
        endpoint: EndpointRef {
            service_id: UuidIdentity::try_from("01900000-0000-7000-8000-000000000101".to_owned())
                .expect("service id"),
            endpoint_id: EndpointId::try_from("claude-local".to_owned()).expect("endpoint id"),
        },
        session_id: SessionId::try_from("agent-sess-1".to_owned()).expect("session id"),
    };
    assert_eq!(record.central_session_id(&target), None);
}
