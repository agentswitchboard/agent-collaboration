use super::{
    PersonDirectSendCheck, PersonDirectSendDecision, PersonMailDeliveryCheck,
    PersonMailDeliveryDecision, admit_person_direct_send, admit_person_mail_delivery,
};
use crate::workspace_collaboration_checkpoints::MachineWorkspaceAllowance;
use workspace_model::WorkspaceId;

fn workspace(serial: u8) -> WorkspaceId {
    format!("019f0000-0000-7000-8000-0000000000{serial:02x}")
        .parse()
        .unwrap()
}

/// Every combination of the three live facts: a nudge is admitted only for a
/// Board user, to a session at home in the named workspace, on an allowed
/// machine; a non-user is refused before anything about the session shows.
#[test]
fn a_nudge_is_admitted_only_from_every_live_fact_together() {
    let nudge = workspace(1);
    for uses_board in [true, false] {
        for home in [None, Some(workspace(1)), Some(workspace(2))] {
            for allowance in [
                MachineWorkspaceAllowance::Active,
                MachineWorkspaceAllowance::Withdrawn,
            ] {
                let decision = admit_person_direct_send(&PersonDirectSendCheck {
                    nudge_workspace_id: nudge.clone(),
                    sender_uses_board: uses_board,
                    recipient_home_workspace_id: home.clone(),
                    recipient_allowance: allowance,
                });
                let expected = if !uses_board {
                    PersonDirectSendDecision::NotPermitted
                } else if home.as_ref() != Some(&nudge) {
                    PersonDirectSendDecision::UnknownSession
                } else if allowance == MachineWorkspaceAllowance::Withdrawn {
                    PersonDirectSendDecision::MachineNotAllowed
                } else {
                    PersonDirectSendDecision::Admitted
                };
                assert_eq!(decision, expected, "{uses_board} {home:?} {allowance:?}");
            }
        }
    }
}

/// Checkpoint 3 fails closed when either live fact was withdrawn after the send.
#[test]
fn a_delivery_needs_the_sender_board_use_and_the_machine_allowance_still() {
    for uses_board in [true, false] {
        for allowance in [
            MachineWorkspaceAllowance::Active,
            MachineWorkspaceAllowance::Withdrawn,
        ] {
            let decision = admit_person_mail_delivery(&PersonMailDeliveryCheck {
                sender_uses_board: uses_board,
                recipient_allowance: allowance,
            });
            let expected = match (uses_board, allowance) {
                (false, _) => PersonMailDeliveryDecision::SenderNoLongerPermitted,
                (true, MachineWorkspaceAllowance::Withdrawn) => {
                    PersonMailDeliveryDecision::MachineNotAllowed
                }
                (true, MachineWorkspaceAllowance::Active) => PersonMailDeliveryDecision::Deliver,
            };
            assert_eq!(decision, expected);
        }
    }
}
