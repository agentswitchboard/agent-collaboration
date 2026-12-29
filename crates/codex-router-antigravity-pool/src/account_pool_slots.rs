//! Commits pure account slot transitions and publishes endpoint retirement.
use super::{
    AccountSlotEffect, AccountSlotEvent, AccountSlotMachine, AccountSlotRefusal, AccountSlotState,
    AntigravityAccountPool, DoorEpoch, PoolError, PoolState, UNBOUND_DOOR_EPOCH, lock,
};
use state_machine_core::{StateMachine, TransitionError};
use uuid::Uuid;

impl AntigravityAccountPool {
    pub async fn wait_endpoint_retired(&self) {
        let mut retired = self.endpoint_retired.subscribe();
        // The pool owns the sender for the lifetime of this wait.
        let _observed = retired.wait_for(|ready| *ready).await;
    }

    pub fn is_endpoint_retired(&self) -> bool {
        *self.endpoint_retired.borrow()
    }

    pub fn runtime_retired(&self, id: Uuid) -> bool {
        lock(&self.state)
            .profiles
            .get(&id)
            .is_some_and(|profile| matches!(profile.slot, AccountSlotState::Retired { .. }))
    }

    pub fn passive_live_door(&self, id: Uuid) -> Result<(i64, DoorEpoch), AccountSlotRefusal> {
        let state = lock(&self.state);
        let profile = state
            .profiles
            .get(&id)
            .ok_or(AccountSlotRefusal::PassiveDoorNotLive)?;
        let (revision, epoch) = AccountSlotMachine::passive_live_door(&profile.slot)?;
        if epoch == UNBOUND_DOOR_EPOCH {
            return Err(AccountSlotRefusal::PassiveDoorNotLive);
        }
        Ok((revision, epoch))
    }

    pub fn retire_at_boot(&self, id: Uuid, revision: i64) -> Result<(), PoolError> {
        self.record_boot_state(id, AccountSlotMachine::retired_at_boot(revision))
    }

    pub(super) fn record_boot_state(
        &self,
        id: Uuid,
        slot: AccountSlotState,
    ) -> Result<(), PoolError> {
        let mut state = lock(&self.state);
        let health = state.profiles.get_mut(&id).ok_or(PoolError::Unavailable)?;
        if health.slot == slot {
            return Ok(());
        }
        if !matches!(
            health.slot,
            AccountSlotState::Live {
                door_epoch: UNBOUND_DOOR_EPOCH,
                ..
            }
        ) {
            return Err(PoolError::Unavailable);
        }
        health.slot = slot;
        self.check_endpoint_retired(&state);
        drop(state);
        if matches!(slot, AccountSlotState::Retired { .. }) {
            self.create_released.notify_waiters();
        }
        Ok(())
    }

    pub fn transition_slot(
        &self,
        id: Uuid,
        mut event: AccountSlotEvent,
    ) -> Result<Vec<AccountSlotEffect>, TransitionError<AccountSlotRefusal>> {
        let mut state = lock(&self.state);
        let health = state.profiles.get_mut(&id).ok_or(TransitionError::Stale)?;
        if let AccountSlotEvent::DispatchRequested {
            endpoint_retired, ..
        } = &mut event
        {
            *endpoint_retired = self.is_endpoint_retired();
        }
        let (slot, effects) = AccountSlotMachine::transition(&health.slot, event)?;
        health.slot = slot;
        if effects.contains(&AccountSlotEffect::CheckEndpointRetired) {
            self.check_endpoint_retired(&state);
            drop(state);
            self.create_released.notify_waiters();
        }
        Ok(effects)
    }

    fn check_endpoint_retired(&self, state: &PoolState) {
        if !self.is_endpoint_retired()
            && state
                .profiles
                .values()
                .all(|profile| matches!(profile.slot, AccountSlotState::Retired { .. }))
        {
            self.endpoint_retired.send_replace(true);
        }
    }
}
