use super::{ExternalProviderSupervisor, SessionRef};
use provider_session_machines::session_turn_machine::{SessionTurn, TurnId};

pub struct RunningProviderTurn {
    pub target: SessionRef,
    pub turn_id: TurnId,
    pub agent_turn_id: Option<String>,
}

impl ExternalProviderSupervisor {
    /// Snapshot before teardown can publish a lost end for an interrupted turn.
    #[must_use]
    pub fn running_turns(&self) -> Vec<RunningProviderTurn> {
        self.inner
            .live_doors()
            .into_iter()
            .flat_map(|door| door.owners.existing_owners())
            .filter_map(|(target, owner)| {
                let snapshots = owner.snapshots();
                let snapshot = snapshots.borrow();
                let (turn_id, agent_turn_id) = match snapshot.turn {
                    SessionTurn::Running { turn } => (
                        turn,
                        snapshot
                            .foreground
                            .as_ref()
                            .map(|fg| fg.input.as_str().to_owned()),
                    ),
                    SessionTurn::Idle => (snapshot.own_turn?.running_turn()?, None),
                    SessionTurn::Cancelling { .. } => return None,
                };
                Some(RunningProviderTurn {
                    target,
                    turn_id,
                    agent_turn_id,
                })
            })
            .collect()
    }
}
