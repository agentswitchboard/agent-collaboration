use super::session_liveness;
use central_link_protocol::person_link_rpc::PersonSessionLiveness;
use fleet_identity_protocol::SessionRecipientStanding;

/// E4: only a session Central would hand a message to now is `active`; an
/// ended, detached or disallowed session is `offline`, and a session actor
/// whose session is gone is a corrupt store, never shown.
#[test]
fn seated_session_liveness_follows_recipient_standing() {
    let session = "019f0000-0000-7000-8000-00000000e001".parse().unwrap();
    assert_eq!(
        session_liveness(&SessionRecipientStanding::Live {
            session_id: session
        })
        .unwrap(),
        PersonSessionLiveness::Active
    );
    let session = "019f0000-0000-7000-8000-00000000e002".parse().unwrap();
    for standing in [
        SessionRecipientStanding::Detached {
            session_id: session,
        },
        SessionRecipientStanding::WorkspaceNotAllowed,
        SessionRecipientStanding::Ended,
    ] {
        assert_eq!(
            session_liveness(&standing).unwrap(),
            PersonSessionLiveness::Offline,
            "{standing:?}"
        );
    }
    assert!(session_liveness(&SessionRecipientStanding::Missing).is_err());
}
