//! Who may load a saved session (`mac-cutover/DEL-15`, Lead decision G6): the read service
//! answers it with the same admission order and the same one refusal as a read, and the load
//! owner runs the load only for an admitted caller, handing its reply over through the barrier
//! of the authority that admitted it.

use std::sync::Arc;

use switchboard_session_calls::{LoadResponse, ReadContractVersion};
use switchboard_session_ports::{GuardedReply, ReleaseBarrier, VerifiedReadPrincipal};
use workspace_ids::SessionReadAddress;

use super::ReadConnection;
use crate::gate_barrier::GateBarrier;
use crate::read_core::{AdmittedAuthority, refused};
use crate::read_service_ports::SessionDirectoryEntry;

/// A caller admitted to load one session.
pub struct AdmittedLoad {
    /// The session as the directory has it now.
    pub entry: SessionDirectoryEntry,
    /// The barrier every reply about this load passes at hand-over.
    pub barrier: Arc<dyn ReleaseBarrier>,
}

/// Whether a load may run.
pub enum LoadAdmission {
    Admitted(AdmittedLoad),
    /// The load ends with this reply: the one refusal, a machine-wide ending, or an addressed
    /// ending for an authorized caller (a moved attachment, an unreadable store).
    Ended(GuardedReply<LoadResponse>),
}

impl ReadConnection {
    /// Admits `principal` to load the session at `address`, in the read service's one order:
    /// machine, readiness, the session, the caller's authority over its workspace binding, then
    /// its attachment generation. A ticket's grants and a local owner's reach decide it exactly
    /// as they decide a read.
    pub async fn admit_load(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
    ) -> LoadAdmission {
        self.admit_leased_load(principal, address, None).await
    }

    pub async fn admit_leased_load(
        &self,
        principal: &VerifiedReadPrincipal,
        address: &SessionReadAddress,
        lease: Option<&workspace_ids::SideLeaseId>,
    ) -> LoadAdmission {
        let admitted_under = AdmittedAuthority::new();
        match self
            .core
            .admit(
                principal,
                address,
                ReadContractVersion::SERVED,
                lease,
                &admitted_under,
            )
            .await
        {
            Ok(admitted) => LoadAdmission::Admitted(AdmittedLoad {
                entry: admitted.entry,
                barrier: Arc::new(GateBarrier::new(
                    Arc::clone(&self.core.gate),
                    admitted.fence,
                )),
            }),
            Err(ended) => {
                let reply = self.core.ending_reply(ended).await;
                LoadAdmission::Ended(self.guarded(reply, admitted_under, refused()))
            }
        }
    }
}
