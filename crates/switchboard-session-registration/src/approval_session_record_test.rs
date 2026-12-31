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

#[tokio::test]
async fn retiring_one_socket_preserves_the_registered_approval_binding() {
    use crate::registration_fixture::{PARENT_ID, RegistrationFixture, parent};
    let fixture = RegistrationFixture::new().await;
    let registrar = fixture.open_registrar().await;
    let id = PARENT_ID.parse().unwrap();
    registrar
        .local_records
        .record_registered(&parent(), &fixture.attachment, &id);
    let slot = Arc::new(OnceLock::from(registrar));
    let record = ApprovalSessionRecord::new(Arc::downgrade(&slot));
    assert_eq!(record.central_session_id(&parent()), Some(id.clone()));
    fixture.request_retirement(&fixture.link());
    assert!(slot.get().unwrap().registered_link().is_err());
    assert_eq!(record.central_session_id(&parent()), Some(id));
}
