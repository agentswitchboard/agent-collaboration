use crate::{ApplyingRequestFailure, ValidatedMachineConnection};
use central_link_protocol::SessionRequestProof;
use central_storage::{GuardedStatement, StoreFailure};
use fleet_identity_protocol::{OrganizationId, SessionProofRefusal};
use std::{future::Future, pin::Pin};
use workspace_model::{ActorIdentityId, Caller, RefusalReason};

pub type SessionAdmissionFuture<'call> = Pin<
    Box<
        dyn Future<
                Output = Result<
                    Result<CheckedRequestSession, SessionProofRefusal>,
                    ApplyingRequestFailure,
                >,
            > + Send
            + 'call,
    >,
>;

/// The actor and optional F9 transition prepared by the session owner.
/// The applying path consumes the transition while holding the organization turn.
pub struct CheckedRequestSession {
    pub(crate) actor: ActorIdentityId,
    pub(crate) confirmation: Option<GuardedStatement>,
}

impl CheckedRequestSession {
    pub fn new(actor: ActorIdentityId, confirmation: Option<GuardedStatement>) -> Self {
        Self {
            actor,
            confirmation,
        }
    }
}

pub type PersonActorPlanFuture<'call> = Pin<
    Box<
        dyn Future<Output = Result<fleet_workspace_access::ActorIdentityPlan, StoreFailure>>
            + Send
            + 'call,
    >,
>;

#[derive(Clone)]
enum CallerProof {
    MachineLink(Option<SessionRequestProof>),
    #[cfg(feature = "test-support")]
    Fixture,
}

/// A claimed caller on a validated connection. Session authority is checked
/// by the applying runtime while it holds the organization turn.
#[derive(Clone)]
pub struct WorkspaceCaller {
    connection: ValidatedMachineConnection,
    caller: Caller,
    proof: CallerProof,
}
impl WorkspaceCaller {
    #[cfg(feature = "test-support")]
    pub fn new(
        connection: ValidatedMachineConnection,
        caller: Caller,
    ) -> Result<Self, workspace_model::RefusalReason> {
        if caller.machine_id() != connection.machine_id() {
            return Err(workspace_model::RefusalReason::MachineRevoked);
        }
        Ok(Self {
            connection,
            caller,
            proof: CallerProof::Fixture,
        })
    }
    /// A public machine link carries only sessions bound to its validated machine.
    pub(crate) fn from_machine_link(
        connection: ValidatedMachineConnection,
        caller: Caller,
        proof: Option<SessionRequestProof>,
    ) -> Result<Self, workspace_model::RefusalReason> {
        if !matches!(caller, Caller::Session(_)) {
            return Err(workspace_model::RefusalReason::InvalidInput {
                field: "caller".to_owned(),
            });
        }
        Ok(Self {
            connection,
            caller,
            proof: CallerProof::MachineLink(proof),
        })
    }

    #[must_use]
    pub fn organization_id(&self) -> &OrganizationId {
        self.connection.organization_id()
    }
    #[must_use]
    pub fn caller(&self) -> &Caller {
        &self.caller
    }
    #[must_use]
    pub fn connection(&self) -> &ValidatedMachineConnection {
        &self.connection
    }

    pub(crate) fn presented_session(
        &self,
    ) -> Result<Option<(&workspace_ids::SessionRef, &SessionRequestProof)>, RefusalReason> {
        let proof = match &self.proof {
            CallerProof::MachineLink(Some(proof)) => proof,
            CallerProof::MachineLink(None) => return Err(RefusalReason::NoSessionSecret),
            #[cfg(feature = "test-support")]
            CallerProof::Fixture => return Ok(None),
        };
        let Caller::Session(claimed) = &self.caller else {
            return Err(RefusalReason::InvalidInput {
                field: "caller".into(),
            });
        };
        Ok(Some((claimed, proof)))
    }
}
