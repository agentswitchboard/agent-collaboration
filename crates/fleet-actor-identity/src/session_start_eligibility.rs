//! Read eligibility in the same loan and through the same authority checks as registration.
use super::{AdmittedCreator, CreatorAdmission, GrantStart, SessionLookupScope, SessionService};
use crate::CentralCreateGrantConsumer;
use central_storage::StoreFailure;
use fleet_identity_protocol::{
    CheckSessionStartEligibility, RegisterFleetSessionReply, RegisterMode, RegisterSessionRefusal,
    SessionKind, SessionStartEligibility, StartAuthority,
};
use fleet_lent_transaction::OrganizationTransaction;
use fleet_machine_login::link_authority::ValidatedMachineConnection;
use sqlx_core::{
    arguments::IntoArguments, column::ColumnIndex, database::Database, decode::Decode,
    encode::Encode, types::Type,
};

impl<Transaction: OrganizationTransaction> SessionService<'_, Transaction>
where
    <Transaction::Database as Database>::Arguments: IntoArguments<Transaction::Database>,
    String: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<String>: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    Option<i64>: Type<Transaction::Database> + for<'r> Decode<'r, Transaction::Database>,
    i64: Type<Transaction::Database>
        + for<'q> Encode<'q, Transaction::Database>
        + for<'r> Decode<'r, Transaction::Database>,
    for<'r> &'r str: ColumnIndex<<Transaction::Database as Database>::Row>,
{
    pub async fn check_session_start_eligibility(
        &mut self,
        connection: &ValidatedMachineConnection,
        proposal: &CheckSessionStartEligibility,
        now: central_engine_model::EngineTime,
        grants: &dyn CentralCreateGrantConsumer,
    ) -> Result<SessionStartEligibility, StoreFailure> {
        use RegisterSessionRefusal as Denial;
        let refused = |reason| Ok(SessionStartEligibility::Refused { reason });
        let unauthorized = || refused(Denial::CreatorNotAllowed {});
        let caller = SessionLookupScope {
            machine_id: connection.machine_id().clone(),
            enrollment_id: connection.enrollment_id().clone(),
        };
        if self.repository.tx.organization_id() != connection.organization_id()
            || !self.is_current(&caller).await?
        {
            return unauthorized();
        }
        let parent = match &proposal.authority {
            StartAuthority::RouterOperator {} => None,
            StartAuthority::SessionOrdinary {
                session_id,
                presented,
            }
            | StartAuthority::Session {
                session_id,
                presented,
            } => {
                let live = match self
                    .checked_session(connection, session_id, presented, None)
                    .await?
                {
                    Ok(session) => session,
                    Err(fleet_identity_protocol::SessionProofRefusal::WorkspaceNotAllowed) => {
                        return refused(Denial::WorkspaceNotAllowed {});
                    }
                    Err(_) => return unauthorized(),
                };
                let kind = if matches!(proposal.authority, StartAuthority::SessionOrdinary { .. }) {
                    crate::GrantedSessionKind::Ordinary
                } else {
                    crate::GrantedSessionKind::Delegate
                };
                if !self.creator_may_start(&live, kind).await? {
                    return unauthorized();
                }
                Some(live.launch.workspace_id)
            }
            StartAuthority::OwnerGrant { grant, .. }
            | StartAuthority::SessionOrdinaryGrant { grant, .. }
            | StartAuthority::ParentGrant { grant, .. } => {
                let kind = match &proposal.authority {
                    StartAuthority::ParentGrant { parent, .. } => SessionKind::Delegate {
                        parent: parent.clone(),
                    },
                    _ => SessionKind::Ordinary {},
                };
                let start = GrantStart {
                    grant,
                    execution: &proposal.execution,
                    program: &proposal.agent_program,
                    kind: &kind,
                    workspace: Some(&proposal.workspace_id),
                    mode: &RegisterMode::Initial {},
                };
                let admission = self
                    .admit_central_grant(connection, &caller, start, now, grants)
                    .await?;
                match (admission, &proposal.authority) {
                    (
                        CreatorAdmission::Admitted(AdmittedCreator::CentralOwnerGrant(owner, _)),
                        StartAuthority::OwnerGrant { person_id, .. },
                    ) if &owner == person_id => None,
                    (
                        CreatorAdmission::Admitted(AdmittedCreator::CentralParentGrant(
                            parent,
                            _,
                            crate::GrantedSessionKind::Delegate,
                        )),
                        StartAuthority::ParentGrant { .. },
                    ) => Some(parent.launch.workspace_id),
                    (
                        CreatorAdmission::Admitted(AdmittedCreator::CentralParentGrant(
                            parent,
                            _,
                            crate::GrantedSessionKind::Ordinary,
                        )),
                        StartAuthority::SessionOrdinaryGrant { creator, .. },
                    ) if creator == &parent.launch.session_id => Some(parent.launch.workspace_id),
                    (
                        CreatorAdmission::Answer(RegisterFleetSessionReply::Refused { reason }),
                        _,
                    ) => return refused(reason),
                    _ => return unauthorized(),
                }
            }
        };
        let workspace_id = match self
            .resolve_workspace(&caller, parent, Some(proposal.workspace_id.clone()))
            .await?
        {
            Ok(id) => id,
            Err(reason) => return refused(reason),
        };
        if !self.owner_may_start(&caller, &workspace_id).await? {
            return refused(Denial::MachineOwnerNotMember {});
        }
        Ok(SessionStartEligibility::Eligible {
            workspace_id,
            binding: proposal.binding().map_err(|_| StoreFailure::Unavailable)?,
        })
    }
}
