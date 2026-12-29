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

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) struct HoldStep {
    pub kind: Hold,
    pub seed: u8,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(crate) enum Edit {
    Delete,
    Pull,
    Send,
}

pub(crate) struct HeldPrompt {
    pub id: RequestId,
    pub neighbour: RequestId,
    pub kind: Hold,
    pub removed: bool,
    part: AdmittedPart,
    receipt: switchboard_session_log::StoredReceipt,
}

impl Hold {
    pub fn reason(self) -> WaitingReason {
        match self {
            Self::Unsupported => WaitingReason::ContentUnsupported,
            Self::Damaged => WaitingReason::TextDamaged,
            Self::Uncertain => WaitingReason::MayHaveBeenSent,
            Self::Withdrawn => WaitingReason::SenderMayNotDrive,
        }
    }
}
impl HoldStep {
    pub fn draw(case: &hegel::TestCase) -> Self {
        use hegel::generators as gs;
        Self {
            kind: case.draw(gs::sampled_from(HOLDS.to_vec())),
            seed: case.draw(gs::integers::<u8>()),
        }
    }

    /// Stage a failure beside an ordinary prompt. Both stay in the generated
    /// session, under the same subsequent lifecycle and command sequence.
    pub async fn exercise(self, rig: &Rig, session: &TestSession) -> HeldPrompt {
        use crate::support::command_rig::{interrupt, queue};
        let actor = driver(person(1), &workspace(1));
        let author = if self.kind == Hold::Withdrawn { 4 } else { 1 };
        let sender = driver(person(author), &workspace(1));
        if rig.agent.running().is_none() {
            rig.agent
                .begin_turn(turn(&format!("hold-{}", rig.new_request_id())));
        }
        let (id, answer) = stage(rig, &sender, session, &two_kib_body(self.seed)).await;
        assert!(matches!(answer, CommandEnding::Queued { .. }), "{answer:?}");
        let neighbour = rig.new_request_id();
        let queued = rig
            .ending(&actor, rig.command(session, &neighbour, queue("waits")))
            .await;
        assert!(matches!(queued, CommandEnding::Queued { .. }));
        let busy = rig.agent.running().expect("running");
        let stop = rig.command(session, &rig.new_request_id(), interrupt(&busy));
        assert!(matches!(
            rig.ending(&actor, stop).await,
            CommandEnding::StopRequested { .. }
        ));
        rig.end_turn(session).await;
        let original = rig
            .waiting(session)
            .await
            .into_iter()
            .find(|e| e.request_id == id)
            .expect("queued");
        let [part @ AdmittedPart::ByReference { .. }] = original.prompt.parts.as_slice() else {
            panic!("paste")
        };
        match self.kind {
            Hold::Unsupported => rig
                .agent
                .answer_next([Placement::Refuse(CommandRefusalCode::ContentUnsupported)]),
            Hold::Withdrawn => rig.gate.record_person(&person(4), 2, Some(false)),
            Hold::Damaged => {
                let mut db = SqliteConnection::connect(&format!("sqlite://{}", rig.path.display()))
                    .await
                    .expect("fixture");
                assert_eq!(
                    sqlx::query(
                        "UPDATE session_body_blobs SET body=zeroblob(full_bytes) WHERE request_id=?"
                    )
                    .bind(id.as_str())
                    .execute(&mut db)
                    .await
                    .expect("damage")
                    .rows_affected(),
                    1
                );
                db.close().await.expect("close");
            }
            Hold::Uncertain => rig.agent.answer_next([Placement::Lost]),
        }
        let send = CommandAction::SendQueuedNow {
            target_request_id: id.clone(),
            expected_version: version(original.version),
        };
        assert!(matches!(
            rig.ending(&actor, rig.command(session, &rig.new_request_id(), send))
                .await,
            CommandEnding::QueueChanged {
                change: QueueChange::Released,
                ..
            }
        ));
        let receipt = rig
            .writer
            .receipt(&session.key, id.as_str())
            .await
            .expect("read")
            .expect("receipt");
        let prompt = HeldPrompt {
            id,
            neighbour,
            kind: self.kind,
            part: part.clone(),
            receipt,
            removed: false,
        };
        let waiting = rig.waiting(session).await;
        assert!(
            waiting
                .iter()
                .any(|e| e.request_id == prompt.neighbour && e.state == WaitingState::Paused)
        );
        assert_eq!(waiting, rig.rebuilt(session).await);
        prompt.check(rig, session, &waiting, false).await;
        prompt
    }
}

impl HeldPrompt {
    pub fn called(&self) -> bool {
        matches!(self.kind, Hold::Uncertain | Hold::Unsupported)
    }
    pub async fn check(
        &self,
        rig: &Rig,
        session: &TestSession,
        entries: &[switchboard_session_log::WaitingEntry],
        archived: bool,
    ) {
        let entry = entries.iter().find(|e| e.request_id == self.id);
        if self.removed || archived {
            assert!(entry.is_none(), "removed prompt reappeared");
        } else {
            let held = entry.expect("accepted prompt disappeared");
            assert_eq!(held.hold_reason, Some(self.kind.reason()));
            assert_eq!(held.state, WaitingState::Paused);
            assert_eq!(held.prompt.parts, std::slice::from_ref(&self.part));
        }
        assert_eq!(
            rig.agent.prompt_calls_for(&self.id),
            usize::from(self.called()),
            "unexpected automatic retry"
        );
        if self.kind == Hold::Uncertain {
            let receipt = rig
                .writer
                .receipt(&session.key, self.id.as_str())
                .await
                .expect("read")
                .expect("claim");
            assert_eq!(
                receipt.state,
                switchboard_session_payloads::CommandReceiptState::Claimed
            );
            assert_eq!(receipt, self.receipt);
        }
    }

    pub async fn edit(&mut self, rig: &Rig, session: &TestSession, edit: Edit) {
        let held = rig
            .waiting(session)
            .await
            .into_iter()
            .find(|e| e.request_id == self.id)
            .expect("listed");
        let expected_version = version(held.version);
        let target_request_id = self.id.clone();
        let action = match edit {
            Edit::Delete => CommandAction::DeleteQueued {
                target_request_id,
                expected_version,
            },
            Edit::Pull => CommandAction::PullBackQueued {
                target_request_id,
                expected_version,
            },
            Edit::Send => CommandAction::SendQueuedNow {
                target_request_id,
                expected_version,
            },
        };
        let actor = driver(person(1), &workspace(1));
        let reply = rig
            .ending(&actor, rig.command(session, &rig.new_request_id(), action))
            .await;
        match edit {
            Edit::Delete => assert!(matches!(
                reply,
                CommandEnding::QueueChanged {
                    change: QueueChange::Deleted,
                    ..
                }
            )),
            Edit::Pull => {
                let AdmittedPart::ByReference { preview, body_ref } = &self.part else {
                    panic!("body")
                };
                assert!(
                    matches!(reply,CommandEnding::QueueChanged{change:QueueChange::PulledBack{parts},..} if parts==[switchboard_session_calls::PulledBackPart::ByReference{preview:preview.clone(),body_ref:body_ref.clone()}])
                );
            }
            Edit::Send => {
                assert_eq!(self.kind, Hold::Uncertain);
                assert!(matches!(
                    reply,
                    CommandEnding::Refused {
                        reason: CommandRefusalCode::SessionStateChanged,
                        ..
                    }
                ));
                return;
            }
        }
        self.removed = true;
    }
}

pub(crate) fn idle_progress(rig: &Rig, entries: &[switchboard_session_log::WaitingEntry]) {
    if rig.agent.running().is_none() {
        assert!(
            entries
                .iter()
                .all(|entry| entry.state == WaitingState::Paused),
            "idle session left runnable work"
        );
    }
}
