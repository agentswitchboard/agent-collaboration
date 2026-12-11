//! How a command for a caller who may drive is refused: with the reason and the next move
//! (R64, R65, R73), recorded as a minimal "refused" receipt when the disk can write (R62), and
//! answered unrecorded when it cannot (R60, D41).

use switchboard_session_calls::CommandEnding;
use switchboard_session_payloads::{CommandRefusalCode, Sha256Hex};

use crate::command_core::{Admitted, CommandCore, EffectCheck};
use crate::command_values::{next_move, refused_event};

impl CommandCore {
    /// Check 2 at effect (R70, D43): `None` while the command's sender may still drive the
    /// session; otherwise the command's refusal, `PermissionWithdrawn`, recorded as any refusal
    /// is, with nothing changed and nothing sent. Called under the session's owner, right
    /// before the command acts, so a command that waited behind another is checked again.
    pub(crate) async fn refuse_unless_effect_allowed(
        &self,
        admitted: &Admitted,
        request_id: &str,
        content_sha256: &Sha256Hex,
    ) -> Option<CommandEnding> {
        match self.effect_allowed(&admitted.fence) {
            EffectCheck::Allowed => None,
            EffectCheck::Withdrawn | EffectCheck::AuthorityUnavailable => Some(
                self.refuse(
                    admitted,
                    request_id,
                    content_sha256,
                    CommandRefusalCode::PermissionWithdrawn,
                )
                .await,
            ),
        }
    }

    /// Records the refusal of a new request and answers it; when the refusal cannot be
    /// flushed it is answered but not recorded (R60, D41).
    pub(crate) async fn refuse(
        &self,
        admitted: &Admitted,
        request_id: &str,
        content_sha256: &Sha256Hex,
        reason: CommandRefusalCode,
    ) -> CommandEnding {
        let event_number = self
            .save(
                &admitted.log_key,
                request_id,
                vec![refused_event(&admitted.person, content_sha256, reason)],
            )
            .await
            .ok()
            .and_then(|numbers| numbers.last().copied());
        CommandEnding::Refused {
            reason,
            next: next_move(reason),
            event_number,
            expected_sequence: None,
        }
    }
}
