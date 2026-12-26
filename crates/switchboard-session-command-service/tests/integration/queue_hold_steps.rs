//! Generated queue transitions shared by the lifecycle and race campaigns.
use crate::r67_r66_bodies_and_bytes::{stage, two_kib_body};
use crate::support::{
    command_rig::{Rig, TestSession, driver, person, turn, version, workspace},
    made_up_agent::Placement,
};
use sqlx::{Connection, SqliteConnection};
use switchboard_session_calls::{CommandAction, CommandEnding, QueueChange};
use switchboard_session_log::{AdmittedPart, WaitingState};
use switchboard_session_payloads::{CommandRefusalCode, WaitingReason};
use workspace_ids::RequestId;

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum Hold {
    Unsupported,
    Withdrawn,
    Damaged,
    Uncertain,
}

pub(crate) const HOLDS: [Hold; 4] = [
    Hold::Unsupported,
    Hold::Withdrawn,
    Hold::Damaged,
    Hold::Uncertain,
];

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct HoldStep {
    pub kind: Hold,
    seed: u8,
    delete: bool,
    resume: bool,
}

impl HoldStep {
    pub fn draw(case: &hegel::TestCase) -> Self {
        use hegel::generators as gs;
        Self {
            kind: case.draw(gs::sampled_from(HOLDS.to_vec())),
            seed: case.draw(gs::integers::<u8>()),
            delete: case.draw(gs::booleans()),
            resume: case.draw(gs::booleans()),
        }
    }

    /// Returns the id exactly when the agent was asked, even if the answer was lost.
    pub async fn exercise(self, rig: &Rig, session: &TestSession) -> Option<RequestId> {
        let sender = driver(person(4), &workspace(1));
        let actor = driver(person(1), &workspace(1));
        rig.agent.begin_turn(turn("before-hold"));
        let (id, answer) = stage(rig, &sender, session, &two_kib_body(self.seed)).await;
        assert!(matches!(answer, CommandEnding::Queued { .. }));
        let original = rig.waiting(session).await.remove(0);
        let [AdmittedPart::ByReference { body_ref, preview }] = original.prompt.parts.as_slice()
        else {
            panic!("staged body")
        };
        let (expected, called) = match self.kind {
            Hold::Unsupported => {
                rig.agent
                    .answer_next([Placement::Refuse(CommandRefusalCode::ContentUnsupported)]);
                (WaitingReason::ContentUnsupported, true)
            }
            Hold::Withdrawn => {
                rig.gate.record_person(&person(4), 2, Some(false));
                (WaitingReason::SenderMayNotDrive, false)
            }
            Hold::Damaged => {
                let mut db = SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
                    .await
                    .expect("fixture");
                let result = sqlx::query(
                    "UPDATE session_body_blobs SET body=zeroblob(full_bytes) WHERE request_id=?",
                )
                .bind(id.as_str())
                .execute(&mut db)
                .await
                .expect("damage");
                assert_eq!(result.rows_affected(), 1);
                db.close().await.expect("close");
                (WaitingReason::TextDamaged, false)
            }
            Hold::Uncertain => {
                rig.agent.answer_next([Placement::Lost]);
                (WaitingReason::MayHaveBeenSent, true)
            }
        };
        rig.end_turn(session).await;
        if rig.agent.running().is_some() {
            rig.end_turn(session).await;
        }
        let held = rig.waiting(session).await;
        assert_eq!(held, rig.rebuilt(session).await);
        assert!(
            matches!(&held[..],[entry] if entry.request_id==id && entry.prompt==original.prompt && entry.state==WaitingState::Paused && entry.hold_reason==Some(expected))
        );
        if self.resume {
            let command = rig.command(session, &rig.new_request_id(), CommandAction::ResumeQueue);
            assert!(matches!(
                rig.ending(&actor, command).await,
                CommandEnding::QueueChanged {
                    change: QueueChange::Resumed,
                    ..
                }
            ));
            assert_eq!(rig.waiting(session).await, held);
        }
        assert_eq!(rig.agent.prompt_calls_for(&id), usize::from(called));
        let expected_version = version(held.first().expect("held prompt").version);
        let action = if self.delete {
            CommandAction::DeleteQueued {
                target_request_id: id.clone(),
                expected_version,
            }
        } else {
            CommandAction::PullBackQueued {
                target_request_id: id.clone(),
                expected_version,
            }
        };
        let answer = rig
            .ending(&actor, rig.command(session, &rig.new_request_id(), action))
            .await;
        if self.delete {
            assert!(matches!(
                answer,
                CommandEnding::QueueChanged {
                    change: QueueChange::Deleted,
                    ..
                }
            ));
        } else {
            assert!(
                matches!(answer,CommandEnding::QueueChanged {change: QueueChange::PulledBack {parts},..} if parts == [switchboard_session_calls::PulledBackPart::ByReference{body_ref:body_ref.clone(),preview:preview.clone()}])
            );
        }
        assert!(rig.waiting(session).await.is_empty());
        assert!(rig.rebuilt(session).await.is_empty());
        called.then_some(id)
    }
}
