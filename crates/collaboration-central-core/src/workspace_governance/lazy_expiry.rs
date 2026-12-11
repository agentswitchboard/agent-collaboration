//! Lazy expiry (`data-and-access-spec` DA-R3) on a governance list. A due
//! pending row ends, with its one audit event, when a list first sees it. Each
//! ending is planned and committed in the organization turn, so two lists, or
//! a list and a turn-holding write, never plan the same row's ending.
//!
//! A list whose caller holds no turn reads first and answers without the turn
//! when nothing is due. When something is due it takes the turn, rereads, and
//! expires only the rows still pending.
use crate::WorkspaceRuntime;
#[cfg(feature = "test-support")]
use crate::governance_list_turn::{ArmedExpiryHold, GovernanceExpiryHold};
use crate::governance_list_turn::{ExpiryPass, ListTurn};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};

impl<Host: CentralStore, Stores: WorkspaceStores> WorkspaceRuntime<Host, Stores> {
    /// The turn a list's expiry commits in, given whether its first read of
    /// the pending rows found any due one.
    pub(super) async fn expiry_pass(&self, list_turn: ListTurn, any_due: bool) -> ExpiryPass<'_> {
        match (list_turn, any_due) {
            (ListTurn::Held, _) => ExpiryPass::Expire(None),
            (ListTurn::NotHeld, false) => ExpiryPass::NothingDue,
            (ListTurn::NotHeld, true) => {
                ExpiryPass::Expire(Some(self.execution.take_central_turn().await))
            }
        }
    }

    /// Test support: a planned expiry reaches its commit.
    #[cfg(feature = "test-support")]
    pub(super) async fn reached_governance_expiry_commit(&self) {
        let armed = self
            .governance_expiry_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(armed) = armed {
            armed.wait_for_release().await;
        }
    }

    /// Test support: hold the next planned governance expiry just before it
    /// commits, until the returned hold is released or dropped.
    #[cfg(feature = "test-support")]
    pub fn hold_governance_expiry_commit(&self) -> GovernanceExpiryHold {
        let (armed, hold) = ArmedExpiryHold::arm();
        *self
            .governance_expiry_hold
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(armed);
        hold
    }
}
