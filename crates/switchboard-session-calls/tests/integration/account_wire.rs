use super::{ADDRESS, PIN_ID, RUN_ID, address, assert_literal};
use switchboard_session_calls::{ReadContractVersion, session_account::*};

#[test]
fn account_switch_request_names_session_target_and_timing() {
    assert_literal(
        &format!(
            r#"{{"address":{ADDRESS},"readVersion":3,"requestId":"{RUN_ID}","targetProfileId":"{PIN_ID}","timing":"atTurnEnd"}}"#
        ),
        &SessionAccountSwitchRequest {
            address: address(),
            read_version: ReadContractVersion::V3,
            request_id: RUN_ID.into(),
            target_profile_id: Some(PIN_ID.into()),
            timing: AccountSwitchTiming::AtTurnEnd,
        },
    );
}

#[test]
fn rollback_state_has_retry_identity_but_command_reply_does_not() {
    let state = format!(
        r#"{{"kind":"rollbackPending","switchId":"{PIN_ID}","requestId":"{RUN_ID}","fromProfileId":"a","toProfileId":"b","timing":"cancelActiveTurnAndContinue","reason":"locked"}}"#
    );
    let reply = format!(r#"{{"kind":"rollbackPending","switchId":"{PIN_ID}","reason":"locked"}}"#);
    assert_literal(
        &state,
        &SessionAccountSwitchState::RollbackPending {
            switch_id: PIN_ID.into(),
            request_id: RUN_ID.into(),
            from_profile_id: "a".into(),
            to_profile_id: "b".into(),
            timing: AccountSwitchTiming::CancelActiveTurnAndContinue,
            reason: "locked".into(),
        },
    );
    assert_literal(
        &reply,
        &SessionAccountSwitchOutcome::RollbackPending {
            switch_id: PIN_ID.into(),
            reason: "locked".into(),
        },
    );
    assert!(serde_json::from_str::<SessionAccountSwitchOutcome>(&state).is_err());
    assert!(serde_json::from_str::<SessionAccountSwitchState>(&reply).is_err());
}

#[test]
fn version_three_inherits_version_two_without_serving_unknown_versions() {
    for (number, served, v2, v3) in [
        (1, true, false, false),
        (2, true, true, false),
        (3, true, true, true),
        (4, false, false, false),
    ] {
        let version = ReadContractVersion::try_from(number).unwrap();
        assert_eq!(
            (
                version.is_served(),
                version.supports_v2(),
                version.supports_v3()
            ),
            (served, v2, v3)
        );
    }
}
