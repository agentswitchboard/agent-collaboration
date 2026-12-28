use collaboration_client::protocol::{NativeActiveFlag, NativeThreadStatus, ProviderSessionState};

use super::PickerRuntimeStatus;

#[test]
fn native_active_waiting_flags_are_blocked() {
    for flag in [
        NativeActiveFlag::WaitingOnApproval,
        NativeActiveFlag::WaitingOnUserInput,
    ] {
        assert_eq!(
            PickerRuntimeStatus::from_native(&NativeThreadStatus::Active {
                active_flags: vec![flag],
            }),
            PickerRuntimeStatus::Blocked
        );
    }
}

#[test]
fn native_statuses_keep_unknown_separate_from_idle() {
    assert_eq!(PickerRuntimeStatus::default(), PickerRuntimeStatus::Unknown);
    assert_eq!(
        PickerRuntimeStatus::from_native(&NativeThreadStatus::Active {
            active_flags: Vec::new(),
        }),
        PickerRuntimeStatus::Active
    );
    assert_eq!(
        PickerRuntimeStatus::from_native(&NativeThreadStatus::Idle),
        PickerRuntimeStatus::Idle
    );
    assert_eq!(
        PickerRuntimeStatus::from_native(&NativeThreadStatus::NotLoaded),
        PickerRuntimeStatus::NotLoaded
    );
    assert_eq!(
        PickerRuntimeStatus::from_native(&NativeThreadStatus::SystemError),
        PickerRuntimeStatus::SystemError
    );
}

#[test]
fn saved_states_have_distinct_labels_and_icons() {
    for (state, expected, label, icon) in [
        (
            ProviderSessionState::Unloaded,
            PickerRuntimeStatus::NotLoaded,
            "Not loaded",
            "◌",
        ),
        (
            ProviderSessionState::Closed,
            PickerRuntimeStatus::Closed,
            "Closed",
            "×",
        ),
        (
            ProviderSessionState::Archived,
            PickerRuntimeStatus::Archived,
            "Archived",
            "▣",
        ),
    ] {
        let status = PickerRuntimeStatus::from_provider(state);
        assert_eq!(status, expected);
        assert_eq!((status.label(), status.icon()), (label, icon));
    }
}
