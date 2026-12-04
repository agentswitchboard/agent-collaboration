use super::*;
use crate::s4a_test_fixtures::as_session;
use workspace_model::central_mail::TimingRequirement;
use workspace_model::s4a_wake_wire::{WakeChangeExtent, WakeOperationKind};

fn send() -> WakeOperation {
    serde_json::from_value(serde_json::json!({
        "kind": "send",
        "operationId": "01890f2e-7b4c-7cc0-98c4-0000000000f1",
        "target": {"machineId": "01890f2e-7b4c-7cc0-98c4-0000000000aa", "sessionId": "target"},
        "timing": {"kind": "interval", "seconds": 300},
        "expiry": {"kind": "at", "at": "2026-12-02T10:30:00Z"},
        "text": "secret plan text",
        "deliveryMode": "queue",
        "onExisting": "refuse",
    }))
    .unwrap()
}

fn show() -> WakeOperation {
    serde_json::from_value(serde_json::json!({
        "kind": "show", "wakeId": "01890f2e-7b4c-7cc0-98c4-0000000000a1",
    }))
    .unwrap()
}

fn every_refusal() -> Vec<WakeRefusal> {
    vec![
        WakeRefusal::timing("timing.seconds", TimingRequirement::FiveMinuteGrid),
        WakeRefusal::timing("timing.at", TimingRequirement::WithinSevenDays),
        WakeRefusal::timing("timing.at", TimingRequirement::FutureTime),
        WakeRefusal::out_of_range("expiry.at"),
        WakeRefusal::invalid("timing.timezone"),
        WakeRefusal::ExpiryRequired,
        WakeRefusal::LifetimeTooLong {
            max_seconds: 604_800,
        },
        WakeRefusal::WakeExists {
            existing_wake_id: "01890f2e-7b4c-7cc0-98c4-0000000000a9".parse().unwrap(),
            creator: as_session("creator").as_creator(),
        },
        WakeRefusal::NotAuthorized,
        WakeRefusal::InvalidState {
            current: WakeState::Cancelled,
            required: WakeState::Active,
        },
        WakeRefusal::NoOccurrence,
        WakeRefusal::StaleAttempt,
        WakeRefusal::DeliverySuperseded,
        WakeRefusal::DeliveryAlreadyOpen,
        WakeRefusal::WakeExpired,
        WakeRefusal::InvalidIdentifier,
    ]
}

#[test]
fn every_refusal_is_a_closed_error_about_the_send_that_echoes_no_text() {
    let operation = send();
    for refusal in every_refusal() {
        let error = from_domain(&refusal).about(&operation).unwrap();
        assert!(
            error.concerns(&operation.subject()),
            "{refusal:?}: {error:?}"
        );
        assert_eq!(error.what_changed, error.class.what_changed());
        let wire = serde_json::to_string(&error).unwrap();
        assert!(!wire.contains("secret plan text"), "{wire}");
        assert!(!error.to_string().contains("secret plan text"));
        let round_trip: WakeOperationError = serde_json::from_str(&wire).unwrap();
        assert_eq!(round_trip, error);
    }
}

#[test]
fn a_refused_send_names_the_wake_that_holds_the_slot() {
    let holder: WakeId = "01890f2e-7b4c-7cc0-98c4-0000000000a9".parse().unwrap();
    let error = from_domain(&WakeRefusal::WakeExists {
        existing_wake_id: holder.clone(),
        creator: as_session("creator").as_creator(),
    })
    .about(&send())
    .unwrap();
    assert_eq!(error.code, WakeErrorCode::WakeExists);
    assert_eq!(error.wake_id, Some(holder));
}

#[test]
fn reads_and_writes_get_the_next_step_their_kind_allows() {
    for (operation, kind) in [
        (send(), WakeOperationKind::Send),
        (show(), WakeOperationKind::Show),
    ] {
        assert_eq!(operation.kind(), kind);
        for refusal in [
            Refusal::wake_not_found(),
            Refusal::not_authorized(WakeFieldName::WakeId),
            Refusal::change_moved(),
            Refusal::invalid(
                WakeErrorCode::RecipientSessionMissing,
                WakeFieldName::Target,
                WakeNextAction::FixRequest,
            ),
        ] {
            let error = refusal.about(&operation).unwrap();
            assert!(error.concerns(&operation.subject()));
            assert_eq!(error.what_changed, WakeChangeExtent::Nothing);
        }
    }
    let conflict = Refusal::operation_id_reused().about(&send()).unwrap();
    assert_eq!(conflict.class, WakeErrorClass::OperationConflict {});
    assert_eq!(conflict.code, WakeErrorCode::OperationIdReused);
}
