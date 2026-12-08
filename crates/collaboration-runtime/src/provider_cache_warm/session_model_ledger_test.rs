use super::*;
use collaboration_protocol::EndpointId;
use provider_session_machines::session_owner::ObservedSetting;

fn endpoint(name: &str) -> EndpointRef {
    EndpointRef {
        service_id: "0ff962c5-7fa3-4c18-a5ca-1bbe8db09e89"
            .to_owned()
            .try_into()
            .expect("service ID"),
        endpoint_id: EndpointId::try_from(name.to_owned()).expect("endpoint ID"),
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

    assert!(ledger.record(&cursor, "session-a", Some(named("gpt-5"))));
    assert!(
        !ledger.record(&cursor, "session-a", Some(named("gpt-5"))),
        "the same model again is no change"
    );
    assert!(ledger.record(&cursor, "session-a", Some(named("composer-1"))));
    assert!(
        ledger.record(&cursor, "session-a", None),
        "forgetting is a change"
    );
    assert!(
        !ledger.record(&cursor, "session-a", None),
        "forgetting nothing is no change"
    );
}

#[test]
fn the_ledger_keeps_each_session_apart_and_forgets_on_request() {
    let ledger = SessionModelLedger::default();
    let cursor = endpoint("cursor-local");
    let claude = endpoint("claude-local");
    ledger.record(&cursor, "session-a", Some(named("gpt-5")));
    ledger.record(&claude, "session-a", Some(named("claude-opus-4.5")));

    assert_eq!(ledger.model_for(&cursor, "session-a"), Some(named("gpt-5")));
    assert_eq!(ledger.model_for(&cursor, "session-b"), None);

    ledger.record(&cursor, "session-a", None);
    assert_eq!(ledger.model_for(&cursor, "session-a"), None);
    assert_eq!(
        ledger.model_for(&claude, "session-a"),
        Some(named("claude-opus-4.5"))
    );
}

#[test]
fn a_self_toggle_finds_its_model_by_session_id_unless_two_endpoints_disagree() {
    let ledger = SessionModelLedger::default();
    ledger.record(&endpoint("cursor-local"), "session-a", Some(named("gpt-5")));

    assert_eq!(
        ledger.model_for_local_session("session-a"),
        Some(named("gpt-5"))
    );
    assert_eq!(ledger.model_for_local_session("session-b"), None);

    ledger.record(&endpoint("claude-local"), "session-a", Some(named("gpt-5")));
    assert_eq!(
        ledger.model_for_local_session("session-a"),
        Some(named("gpt-5")),
        "two endpoints agreeing still name the model"
    );
    ledger.record(
        &endpoint("claude-local"),
        "session-a",
        Some(named("claude-opus-4.5")),
    );
    assert_eq!(
        ledger.model_for_local_session("session-a"),
        None,
        "an ambiguous session id names no model"
    );
}
