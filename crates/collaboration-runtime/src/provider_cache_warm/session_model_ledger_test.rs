use super::*;
use collaboration_protocol::EndpointId;
use provider_session_machines::{
    SessionGeneration,
    session_owner::{ConnectionEpoch, ObservedSetting, OwnerAddress, OwnerIncarnation},
};

fn endpoint(name: &str) -> EndpointRef {
    EndpointRef {
        service_id: "0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89"
            .to_owned()
            .try_into()
            .expect("service ID"),
        endpoint_id: EndpointId::try_from(name.to_owned()).expect("endpoint ID"),
    }
}

fn fixture_run(owner_seq: u64) -> WarmRun {
    let owner_id =
        uuid::Uuid::from_u128(0x0000_0000_0000_7000_8000_0000_0000_0000 + u128::from(owner_seq));
    WarmRun {
        owner_seq,
        owner: OwnerAddress {
            incarnation: OwnerIncarnation(owner_id),
            connection_epoch: ConnectionEpoch(owner_id),
        },
        generation: SessionGeneration::from_number(1),
    }
}

fn settings(value: ObservedSetting) -> BTreeMap<ProviderSettingKind, SettingEvidence> {
    BTreeMap::from([(
        ProviderSettingKind::Model,
        SettingEvidence { value, cause: None },
    )])
}

fn named(text: &str) -> SettingValueId {
    SettingValueId(text.to_owned())
}

#[test]
fn a_confirmed_or_last_confirmed_model_is_kept_as_confirmed_and_an_unknown_one_is_not() {
    assert_eq!(
        confirmed_session_model(&settings(ObservedSetting::Confirmed(named(" GPT-5 ")))),
        Some(named(" GPT-5 "))
    );
    assert_eq!(
        confirmed_session_model(&settings(ObservedSetting::LastConfirmed(named(
            "composer-1"
        )))),
        Some(named("composer-1"))
    );
    assert_eq!(
        confirmed_session_model(&settings(ObservedSetting::Unknown)),
        None
    );
    assert_eq!(confirmed_session_model(&BTreeMap::new()), None);
}

#[test]
fn recording_reports_a_change_only_when_the_model_differs() {
    let ledger = SessionModelLedger::default();
    let cursor = endpoint("cursor-local");

    assert!(ledger.record_for_run(&cursor, "session-a", fixture_run(1), Some(named("gpt-5"))));
    assert!(
        !ledger.record_for_run(&cursor, "session-a", fixture_run(1), Some(named("gpt-5"))),
        "the same model again is no change"
    );
    assert!(ledger.record_for_run(
        &cursor,
        "session-a",
        fixture_run(1),
        Some(named("composer-1"))
    ));
    assert!(
        ledger.record_for_run(&cursor, "session-a", fixture_run(1), None),
        "forgetting is a change"
    );
    assert!(
        !ledger.record_for_run(&cursor, "session-a", fixture_run(1), None),
        "forgetting nothing is no change"
    );
}

#[test]
fn the_ledger_keeps_each_session_apart_and_forgets_on_request() {
    let ledger = SessionModelLedger::default();
    let cursor = endpoint("cursor-local");
    let claude = endpoint("claude-local");
    ledger.record_for_run(&cursor, "session-a", fixture_run(1), Some(named("gpt-5")));
    ledger.record_for_run(
        &claude,
        "session-a",
        fixture_run(1),
        Some(named("claude-opus-4.5")),
    );

    assert_eq!(
        ledger.model_for_run(&cursor, "session-a", fixture_run(1)),
        Some(named("gpt-5"))
    );
    assert_eq!(
        ledger.model_for_run(&cursor, "session-b", fixture_run(1)),
        None
    );

    ledger.record_for_run(&cursor, "session-a", fixture_run(1), None);
    assert_eq!(
        ledger.model_for_run(&cursor, "session-a", fixture_run(1)),
        None
    );
    assert_eq!(
        ledger.model_for_run(&claude, "session-a", fixture_run(1)),
        Some(named("claude-opus-4.5"))
    );
}

#[test]
fn a_self_toggle_finds_its_model_by_session_id_unless_two_endpoints_disagree() {
    let ledger = SessionModelLedger::default();
    ledger.record_for_run(
        &endpoint("cursor-local"),
        "session-a",
        fixture_run(1),
        Some(named("gpt-5")),
    );

    assert_eq!(
        ledger.model_for_local_session("session-a"),
        Some(named("gpt-5"))
    );
    assert_eq!(ledger.model_for_local_session("session-b"), None);

    ledger.record_for_run(
        &endpoint("claude-local"),
        "session-a",
        fixture_run(1),
        Some(named("gpt-5")),
    );
    assert_eq!(
        ledger.model_for_local_session("session-a"),
        Some(named("gpt-5")),
        "two endpoints agreeing still name the model"
    );
    ledger.record_for_run(
        &endpoint("claude-local"),
        "session-a",
        fixture_run(1),
        Some(named("claude-opus-4.5")),
    );
    assert_eq!(
        ledger.model_for_local_session("session-a"),
        None,
        "an ambiguous session id names no model"
    );
}

#[test]
fn recording_the_same_model_for_a_new_run_moves_its_ownership() {
    let ledger = SessionModelLedger::default();
    let cursor = endpoint("cursor-local");
    let old = fixture_run(1);
    let new = fixture_run(2);
    let conflicting_owner = WarmRun {
        owner: fixture_run(3).owner,
        ..new
    };

    assert!(ledger.record_for_run(&cursor, "session-a", old, Some(named("same"))));
    assert!(!ledger.record_for_run(&cursor, "session-a", new, Some(named("same"))));
    assert!(!ledger.record_for_run(&cursor, "session-a", old, Some(named("old"))));
    assert!(!ledger.record_for_run(&cursor, "session-a", old, None));
    assert!(!ledger.forget_for_run(&cursor, "session-a", old));
    assert!(!ledger.record_for_run(
        &cursor,
        "session-a",
        conflicting_owner,
        Some(named("other"))
    ));
    assert!(!ledger.record_for_run(&cursor, "session-a", conflicting_owner, None));
    assert!(!ledger.forget_for_run(&cursor, "session-a", conflicting_owner));
    assert_eq!(
        ledger.model_for_run(&cursor, "session-a", new),
        Some(named("same"))
    );
    assert!(ledger.forget_for_run(&cursor, "session-a", new));
}
