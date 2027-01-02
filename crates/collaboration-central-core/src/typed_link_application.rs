//! The application port for typed link calls and scheduled approval expiry.
use crate::ValidatedMachineConnection;
use central_link_protocol::{CentralCall, CentralCallReply, TypedCallResult};
use central_storage::StoreFailure;
use std::{future::Future, pin::Pin};

pub type CentralCallDispatch = Result<TypedCallResult<CentralCallReply>, StoreFailure>;
pub struct AppliedApprovalDeadline {
    pub outcome: fleet_engine::CheckedDueUnit<std::convert::Infallible>,
    pub completion: Option<LinkCallCompletion>,
}

pub type LinkCallCompletion = Pin<Box<dyn Future<Output = ()> + Send + 'static>>;

/// Post-commit signal identifying a moved Central session whose queued backlog
/// should be paged onto `machine_id`'s already-connected socket without
/// re-offering unrelated sessions on that machine, along with its prior
/// attachment machine whose open socket must retire moved-away mail claims.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct MovedSessionBacklog {
    pub machine_id: workspace_ids::MachineId,
    pub central_session_id: workspace_ids::CentralSessionId,
    pub previous_machine_id: Option<workspace_ids::MachineId>,
}

/// Shortcut to the post-commit carrier work and the separate run-registration continuation.
pub struct CentralCallWork {
    pub machine_change_notices: Vec<crate::CommittedMachineChangeNotice>,
    pub result: CentralCallDispatch,
    pub committed_delivery: Option<LinkCallCompletion>,
    pub completion: Option<LinkCallCompletion>,
    pub mail_backlog_ready: Option<MovedSessionBacklog>,
}

impl From<TypedCallResult<CentralCallReply>> for CentralCallWork {
    fn from(result: TypedCallResult<CentralCallReply>) -> Self {
        Self {
            machine_change_notices: Vec::new(),
            result: Ok(result),
            committed_delivery: None,
            completion: None,
            mail_backlog_ready: None,
        }
    }
}

/// A fixture person's decision on a provider approval; it always chooses offered option 1.
#[cfg(feature = "test-support")]
#[derive(serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FixtureApprovalDecision {
    pub request_id: workspace_ids::ApprovalRequestId,
    pub operation_id: workspace_ids::RequestId,
    pub person_id: workspace_ids::PersonId,
}

/// The physical socket's binding as the host read it on a current socket.
/// Only run registration holds the organization turn while using it (see
/// [`approval_holder_call_binds_socket`]).
pub enum TypedCallCarrier {
    Session {
        vocabulary: central_link_protocol::MacVocabulary,
    },
    Approval {
        vocabulary: central_link_protocol::MacVocabulary,
        registered_run: Option<workspace_ids::RouterRunId>,
        recover_after_registration: bool,
    },
}

impl TypedCallCarrier {
    #[must_use]
    pub const fn vocabulary(&self) -> central_link_protocol::MacVocabulary {
        match self {
            Self::Session { vocabulary } | Self::Approval { vocabulary, .. } => *vocabulary,
        }
    }
}

/// Whether a holder call changes the physical socket's run binding. Only run
/// registration does, so only it holds the organization turn from reading the
/// binding to binding the run. A raise or stop reads the binding on a current
/// socket and is serialized by its approval transaction, which rechecks the
/// lent link's authority.
pub fn approval_holder_call_binds_socket(request: Option<&CentralCall>) -> bool {
    matches!(request, Some(CentralCall::RegisterRun(_)))
}

pub fn is_approval_holder_call(request: Option<&CentralCall>) -> bool {
    match request {
        Some(
            CentralCall::RegisterRun(_)
            | CentralCall::Raise(_)
            | CentralCall::Stop(_)
            | CentralCall::ActivateApprovalLeaseAck(_)
            | CentralCall::ExpireApprovalLease(_),
        ) => true,
        Some(
            CentralCall::ListOrganizationWorkspaces(_)
            | CentralCall::CreateOrganizationWorkspace(_)
            | CentralCall::LookupOrganizationWorkspace(_)
            | CentralCall::OrganizationTicketSigningKeys(_)
            | CentralCall::ReadOrganizationChangeRecords(_)
            | CentralCall::EngineRepair(_)
            | CentralCall::RevokeOrganizationMachineEnrollment(_)
            | CentralCall::ListOrganizationMachines(_)
            | CentralCall::SetMachineWorkspaceAllowance(_)
            | CentralCall::GrantApprovalLease(_)
            | CentralCall::RevokeApprovalLease(_)
            | CentralCall::ListApprovalLeases(_)
            | CentralCall::ListPersonApprovals(_)
            | CentralCall::ReadPersonApproval(_)
            | CentralCall::DecidePersonApproval(_)
            | CentralCall::RecordOwnerDecision(_)
            | CentralCall::WorkspaceCollaboration(_)
            | CentralCall::WorkspaceBot(_)
            | CentralCall::WorkspaceMembership(_)
            | CentralCall::WorkspaceJoinRequest(_)
            | CentralCall::UpdateOrgWorkspaceSettings(_)
            | CentralCall::PersonSessionApproval(_)
            | CentralCall::PersonListSchedules(_)
            | CentralCall::PersonDisableSchedule(_)
            | CentralCall::PersonManageSchedule(_)
            | CentralCall::PersonEnableSchedule(_)
            | CentralCall::PersonListRetiredWakes(_)
            | CentralCall::PersonRetryWakeDelivery(_)
            | CentralCall::PersonDiscardWakeDelivery(_)
            | CentralCall::PersonDeleteWorkLogText(_)
            | CentralCall::SessionActionApproval(_)
            | CentralCall::CheckSessionStartEligibility(_)
            | CentralCall::ReadMachineWorkspaces(_)
            | CentralCall::RegisterFleetSession(_)
            | CentralCall::CloseSession(_)
            | CentralCall::ReopenSession(_)
            | CentralCall::ListWorkspaceSessions(_)
            | CentralCall::ControlRemoteSession(_)
            | CentralCall::ReadMachineSessionControlState(_)
            | CentralCall::StageRemotePromptPart(_)
            | CentralCall::PromptRemoteSession(_)
            | CentralCall::ReadRemotePromptPart(_)
            | CentralCall::ReportRemotePromptOutcome(_)
            | CentralCall::ListClosedMachineSessions(_)
            | CentralCall::EndFleetSession(_)
            | CentralCall::EndedSessionsSince(_)
            | CentralCall::PromoteEphemeralSession(_)
            | CentralCall::UpdateSessionTitle(_)
            | CentralCall::PersonCloseSession(_)
            | CentralCall::PersonReopenSession(_)
            | CentralCall::ListPersonSessions(_)
            | CentralCall::IssueMachineCapabilityTicket(_)
            | CentralCall::ListWorkspaceThreads(_)
            | CentralCall::ListThreadPosts(_)
            | CentralCall::PostToThread(_)
            | CentralCall::FetchPersonInbox(_)
            | CentralCall::SendPersonDirectNudge(_)
            | CentralCall::CreateSession(_)
            | CentralCall::AuthorizeSessionReattachment(_)
            | CentralCall::ReattachSession(_)
            | CentralCall::ListApprovalsForSession(_)
            | CentralCall::ReadApprovalForSession(_)
            | CentralCall::DecideApprovalAsSession(_)
            | CentralCall::PassOnApproval(_)
            | CentralCall::ReportMessageWaits(_)
            | CentralCall::MessageStatusDetail(_)
            | CentralCall::WakeCommand(_)
            | CentralCall::ScheduleCommand(_)
            | CentralCall::ReportScheduleRunOutcome(_)
            | CentralCall::WaitWakeFirstFire(_)
            | CentralCall::KeepWarmCommand(_)
            | CentralCall::McpPerson(_),
        )
        | None => false,
    }
}

/// Verified Organization Owner authority handed from person-link admission
/// into the session reattachment transaction.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerReattachAuthority {
    pub organization_id: fleet_identity_protocol::OrganizationId,
    pub person_id: workspace_ids::PersonId,
    pub organization_revision: i64,
    pub person_revision: i64,
    pub valid_until_ms: fleet_identity_protocol::UnixMillis,
}

/// The signed-in Owner asking Central to start a session on a machine, as
/// verified on the Person link (`workspace-collaboration/DEL-04`). The
/// dispatcher binds it, with the Owner's membership and the machine's
/// allowance, into the single-use create grant.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnerCreateAuthority {
    pub person_id: workspace_ids::PersonId,
    pub organization_revision: i64,
    pub person_revision: i64,
    pub valid_until_ms: fleet_identity_protocol::UnixMillis,
}

/// Admission witnesses travel to the same transaction as the saved-state change.
pub struct AdmittedPersonSessionControl {
    pub connection: crate::PersonSocketAttachment,
    pub floor_guards: Vec<central_storage::GuardedStatement>,
    pub membership: workspace_model::workspace_membership::MembershipGeneration,
    pub target: central_link_protocol::person_link_rpc::PersonSessionTarget,
    pub action: central_link_protocol::session_remote_ops_rpc::RemoteSessionAction,
}

/// How Central answered a signed-in Owner's `CreateSession`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum PersonCreateSessionOutcome {
    /// The target registered a session under the grant. The Person link
    /// discloses it only after re-checking the caller (DA-R5 final handoff).
    Created(PersonCreatedSession),
    Refused(central_link_protocol::session_create_rpc::CreateRemoteSessionRefusal),
    /// The Owner is not an active member of the workspace with `UseMachines`.
    NotPermitted,
}

/// A session registered for a signed-in Owner, and the membership
/// incarnation its grant was minted under (`data-and-access-spec` DA-R5).
/// The session stays committed whatever the final handoff decides.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct PersonCreatedSession {
    pub target: workspace_ids::SessionRef,
    pub central_session_id: workspace_ids::CentralSessionId,
    pub provider_endpoint: central_link_protocol::session_create_rpc::RemoteProviderEndpoint,
    pub workspace_id: workspace_ids::WorkspaceId,
    pub membership_generation: workspace_model::workspace_membership::MembershipGeneration,
}

impl PersonCreatedSession {
    /// The reply that discloses the session to its caller.
    #[must_use]
    pub fn into_reply(self) -> central_link_protocol::session_create_rpc::CreateRemoteSessionReply {
        central_link_protocol::session_create_rpc::CreateRemoteSessionReply::Created {
            target: self.target,
            central_session_id: self.central_session_id,
            provider_endpoint: self.provider_endpoint,
        }
    }
}

pub type SessionStandingsFuture<'call> = Pin<
    Box<
        dyn Future<
                Output = Result<
                    std::collections::BTreeMap<
                        workspace_ids::CentralSessionId,
                        fleet_identity_protocol::DisplayStanding<
                            fleet_identity_protocol::SessionStandingRecord,
                        >,
                    >,
                    StoreFailure,
                >,
            > + Send
            + 'call,
    >,
>;

/// Dispatches a registered call using the machine identity verified on this connection.
pub trait CentralLinkDispatcher: Send + Sync {
    fn plan_verified_person_actor<'call>(
        &'call self,
        organization: &'call fleet_identity_protocol::OrganizationId,
        person: &'call workspace_ids::PersonId,
        now: central_engine_model::EngineTime,
    ) -> crate::PersonActorPlanFuture<'call>;

    fn session_recipient_standings_by_ids<'call>(
        &'call self,
        organization: &'call fleet_identity_protocol::OrganizationId,
        ids: &'call [workspace_ids::CentralSessionId],
    ) -> SessionStandingsFuture<'call>;

    fn session_recipient_standing<'call>(
        &'call self,
        organization: &'call fleet_identity_protocol::OrganizationId,
        address: &'call workspace_ids::SessionRef,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        fleet_identity_protocol::SessionRecipientStanding,
                        StoreFailure,
                    >,
                > + Send
                + 'call,
        >,
    >;

    fn authenticate_workspace_session<'call>(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        claimed: &'call workspace_ids::SessionRef,
        proof: &'call central_link_protocol::SessionRequestProof,
    ) -> crate::workspace_caller::SessionAdmissionFuture<'call>;

    #[cfg(feature = "test-support")]
    fn fixture_decide_approval(
        &self,
        _organization: fleet_identity_protocol::OrganizationId,
        _decision: FixtureApprovalDecision,
    ) -> Pin<Box<dyn Future<Output = Result<Option<LinkCallCompletion>, StoreFailure>> + Send + '_>>
    {
        Box::pin(async { Err(StoreFailure::Unavailable) })
    }

    fn recover_session_controls(&self, machine: ValidatedMachineConnection) -> LinkCallCompletion;

    fn recover_approval_endings(
        &self,
        machine: ValidatedMachineConnection,
        run: workspace_ids::RouterRunId,
    ) -> Option<LinkCallCompletion>;

    /// An `Ok` answer means the ending committed, even when its engine alarm
    /// could not be published afterwards.
    fn end_approval_enrollment(
        &self,
        organization: fleet_identity_protocol::OrganizationId,
        invalidation: fleet_contracts::EnrollmentInvalidation,
        statements: Vec<central_storage::GuardedStatement>,
    ) -> Pin<Box<dyn Future<Output = Result<CommittedEnrollmentEnd, StoreFailure>> + Send + '_>>;

    fn recover_approval_notices(
        &self,
        machine: ValidatedMachineConnection,
        run: Option<workspace_ids::RouterRunId>,
    ) -> LinkCallCompletion;

    fn approval_ending_is_owed<'call>(
        &'call self,
        holder: &'call central_link_protocol::approval_rpc::ApprovalHolderTarget,
        request: &'call workspace_ids::ApprovalRequestId,
    ) -> Pin<Box<dyn Future<Output = Result<bool, StoreFailure>> + Send + 'call>>;

    fn approval_notice_deadline<'call>(
        &'call self,
        notice: &'call central_link_protocol::approval_rpc::ApprovalNoticeEnvelope,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<Option<central_engine_model::EngineTime>, StoreFailure>>
                + Send
                + 'call,
        >,
    >;

    fn apply_approval_deadline(
        &self,
        organization: fleet_identity_protocol::OrganizationId,
        deadline: central_engine_model::DueRow,
        pass: &fleet_engine::RunningPass,
    ) -> Pin<
        Box<
            dyn Future<Output = Result<AppliedApprovalDeadline, fleet_engine::CheckedDueFailure>>
                + Send
                + '_,
        >,
    >;

    fn authorize_session_reattachment<'call>(
        &'call self,
        owner: OwnerReattachAuthority,
        request: fleet_identity_protocol::AuthorizeSessionReattachment,
        floor_guards: Vec<central_storage::GuardedStatement>,
    ) -> Pin<
        Box<
            dyn Future<
                    Output = Result<
                        fleet_identity_protocol::AuthorizeSessionReattachmentReply,
                        StoreFailure,
                    >,
                > + Send
                + 'call,
        >,
    >;

    fn dispatch<'call>(
        &'call self,
        machine: &'call ValidatedMachineConnection,
        request: CentralCall,
        carrier: TypedCallCarrier,
    ) -> Pin<Box<dyn Future<Output = Result<CentralCallWork, StoreFailure>> + Send + 'call>>;

    fn dispatch_person_automation(
        &self,
        _call: crate::AdmittedPersonAutomation,
    ) -> Pin<Box<dyn Future<Output = CentralCallDispatch> + Send + '_>> {
        Box::pin(async { Err(StoreFailure::Unavailable) })
    }

    fn dispatch_person_session_control(
        &self,
        _call: AdmittedPersonSessionControl,
    ) -> Pin<Box<dyn Future<Output = CentralCallDispatch> + Send + '_>> {
        Box::pin(async { Err(StoreFailure::Unavailable) })
    }

    fn dispatch_person_create_session<'call>(
        &'call self,
        _organization: &'call fleet_identity_protocol::OrganizationId,
        _caller: OwnerCreateAuthority,
        _request: central_link_protocol::session_create_rpc::CreateRemoteSessionRequest,
    ) -> Pin<
        Box<dyn Future<Output = Result<PersonCreateSessionOutcome, StoreFailure>> + Send + 'call>,
    > {
        Box::pin(async { Err(StoreFailure::Unavailable) })
    }
}

/// An enrollment ending that committed through the approval transaction.
pub struct CommittedEnrollmentEnd {
    /// Approval delivery work the ending released.
    pub completion: Option<LinkCallCompletion>,
    /// An engine alarm that could not be published after the commit.
    pub publication_failure: Option<central_storage::AlarmPublicationFailure>,
}
