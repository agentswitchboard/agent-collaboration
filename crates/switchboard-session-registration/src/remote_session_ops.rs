//! Central owns standing. Absence from a display page never authorizes a reopen.
use crate::{
    CALL_BUDGET, ProviderSessionRegistration, SessionCloseReopenError as Failure,
    session_control_contract::{SessionControlTarget, closed_state},
    session_control_lanes::PendingReopens,
};
use central_link_protocol::session_remote_ops_rpc::{
    MAX_CONTROL_SESSION_IDS, MachineSessionControlState as State, ReadMachineSessionControlState,
    ReadMachineSessionControlStateRpc, SessionControlObservation,
};
use collaboration_protocol::SessionRef;
use switchboard_message_system::{CentralWorkOutcome, RegisteredWorkLink};

use workspace_ids::CentralSessionId;

impl ProviderSessionRegistration {
    pub(super) async fn apply_remote_control<Retire, Close, Reopen>(
        &self,
        permit: &switchboard_message_system::CatchUpPermit,
        scope: central_link_protocol::session_remote_ops_rpc::ControlSessionScope,
        retire: &impl Fn(SessionRef) -> Retire,
        close: &impl Fn(SessionRef) -> Close,
        reopen: &impl Fn(SessionRef) -> Reopen,
    ) -> Result<(), Failure>
    where
        Retire: Future<Output = ()>,
        Close: Future<Output = ()>,
        Reopen: Future<Output = ()>,
    {
        let link = permit.link();
        use central_link_protocol::session_remote_ops_rpc::ControlSessionScope;
        use switchboard_session_store_contracts::SessionDesiredState;
        let ControlSessionScope::Single {
            target_session_id,
            central_session_id,
        } = scope
        else {
            return self
                .sync_session_controls(permit, retire, close, reopen)
                .await;
        };
        let binding = self.control_binding(link, &central_session_id).await?;
        if binding.address.session_id != target_session_id {
            return Err(Failure::NoSuchSession);
        }
        let _lease = self.session_controls.explicit(&binding.session).await;
        let observation = self
            .read_control_states(permit, &[central_session_id])
            .await?
            .pop()
            .ok_or(Failure::OutcomeUnknown)?;
        if !matches_binding(&observation.state, &binding) {
            return Err(Failure::OutcomeUnknown);
        }
        match observation.state {
            State::Closed { closed_at, .. } => {
                self.mirror_session_state(link, &binding, closed_state(&closed_at)?)
                    .await?;
                self.session_controls.committed(&binding.session);
                self.calls
                    .stop_waiting_notices_for_closed_session(&binding.address)
                    .await
                    .map_err(|_| Failure::OutcomeUnknown)?;
                close(binding.session).await;
            }
            State::Open { .. } => {
                self.mirror_session_state(link, &binding, SessionDesiredState::Open)
                    .await?;
                self.session_controls.committed(&binding.session);
                reopen(binding.session).await;
            }
            State::Ended { settlement, .. } => {
                self.mirror_control_ending(link, &binding, settlement)
                    .await?;
                self.session_controls.committed(&binding.session);
                retire(binding.session).await;
            }
            State::NotFound {} | State::Unreadable {} => return Err(Failure::OutcomeUnknown),
        }
        Ok(())
    }

    async fn read_control_states(
        &self,
        permit: &switchboard_message_system::CatchUpPermit,
        ids: &[CentralSessionId],
    ) -> Result<Vec<SessionControlObservation>, Failure> {
        let link = permit.link();
        let request = ReadMachineSessionControlState::new(ids.to_vec())
            .map_err(|_| Failure::OutcomeUnknown)?;
        let CentralWorkOutcome::Answered(reply) = self
            .calls
            .catch_up::<ReadMachineSessionControlStateRpc>(
                permit,
                link.enrollment().organization_id.clone(),
                request,
                CALL_BUDGET,
            )
            .await
        else {
            return Err(Failure::Unavailable);
        };
        if !reply
            .states
            .iter()
            .map(|row| &row.central_session_id)
            .eq(ids)
        {
            return Err(Failure::OutcomeUnknown);
        }
        Ok(reply.states)
    }

    async fn control_binding(
        &self,
        link: &RegisteredWorkLink,
        id: &CentralSessionId,
    ) -> Result<SessionControlTarget, Failure> {
        let credential = self
            .credentials
            .lock()
            .await
            .lookup_session_credential_by_central_id(id)
            .await
            .map_err(|_| Failure::Unavailable)?
            .ok_or(Failure::NoSuchSession)?;
        self.control_target(link, credential).await
    }

    pub(super) async fn confirm_session_controls<Retire, Close, Reopen>(
        &self,
        permit: &switchboard_message_system::CatchUpPermit,
        mut pending: PendingReopens,
        retire: &impl Fn(SessionRef) -> Retire,
        close: &impl Fn(SessionRef) -> Close,
        reopen: &impl Fn(SessionRef) -> Reopen,
    ) -> Result<(), Failure>
    where
        Retire: Future<Output = ()>,
        Close: Future<Output = ()>,
        Reopen: Future<Output = ()>,
    {
        let link = permit.link();
        let ids: Vec<_> = pending.targets.keys().cloned().collect();
        let mut incomplete = false;
        let mut confirmed = Vec::new();
        for batch in ids.chunks(MAX_CONTROL_SESSION_IDS) {
            for observation in self.read_control_states(permit, batch).await? {
                let id = observation.central_session_id;
                let target = pending.targets.remove(&id).ok_or(Failure::OutcomeUnknown)?;
                let Some(_lease) = self.session_controls.recovery(&pending.walk, &target).await
                else {
                    continue;
                };
                let Ok(binding) = self.control_binding(link, &id).await else {
                    incomplete = true;
                    continue;
                };
                if binding.session != target || !matches_binding(&observation.state, &binding) {
                    incomplete = true;
                    continue;
                }
                match observation.state {
                    State::Open { .. } => confirmed.push(binding),
                    State::Closed { closed_at, .. } => {
                        self.mirror_session_state(link, &binding, closed_state(&closed_at)?)
                            .await?;
                        self.calls
                            .stop_waiting_notices_for_closed_session(&binding.address)
                            .await
                            .map_err(|_| Failure::OutcomeUnknown)?;
                        close(target).await;
                    }
                    State::Ended { settlement, .. } => {
                        self.mirror_control_ending(link, &binding, settlement)
                            .await?;
                        retire(target).await;
                    }
                    State::Unreadable {} | State::NotFound {} => incomplete = true,
                }
            }
        }
        self.apply_confirmed_reopens(link, &pending.walk, confirmed, reopen)
            .await?;
        if incomplete {
            Err(Failure::OutcomeUnknown)
        } else {
            Ok(())
        }
    }
}

fn matches_binding(state: &State, target: &SessionControlTarget) -> bool {
    match state {
        State::Open {
            agent_session_id,
            attachment_generation,
        }
        | State::Closed {
            agent_session_id,
            attachment_generation,
            ..
        }
        | State::Ended {
            agent_session_id,
            attachment_generation,
            ..
        } => {
            agent_session_id == &target.address.session_id
                && attachment_generation == &target.generation
        }
        State::Unreadable {} | State::NotFound {} => false,
    }
}
