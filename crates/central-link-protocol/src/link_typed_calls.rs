//! Registered RPC calls carried by an authenticated Central link.
#![deny(clippy::wildcard_enum_match_arm)]
use crate::harness_accounts_mac_rpc::{
    ApplyMachineProfilePolicyRpc, BeginMachineOnboardingRpc, CancelMachineOnboardingRpc,
    PublishMachineHarnessSnapshotRpc, RegisterMachineHandoffKeyRpc,
    ReportMachineOnboardingChallengeRpc, ReportWorkspaceExtensionProjectionRpc,
    SettleMachineOnboardingCeremonyRpc, SubmitMachineOnboardingEnvelopeRpc,
    SyncWorkspaceExtensionsRpc,
};
use crate::person_link_rpc::{
    ListMachineHarnessSnapshotsRpc, MachineOnboardingRpc, ReadWorkspaceHarnessUsageRpc,
    SetMachineProfilePolicyRpc, WorkspaceExtensionsRpc,
};
use crate::{
    CorrelationId, FrameDirection, MachineLinkCloseCode,
    approval_rpc::{
        ApprovalNoticeRpc, DecideApprovalAsSessionRpc, DeliverEndingRpc,
        ListApprovalsForSessionRpc, PassOnApprovalForSessionRpc, RaiseApprovalRpc,
        ReadApprovalForSessionRpc, RegisterRunRpc, StopApprovalRpc,
    },
    keep_warm_rpc::KeepWarmCommandRpc,
    machine_workspaces_rpc::ReadMachineWorkspacesRpc,
    mcp_control_plane_rpc::McpPersonRpc,
    message_wait_rpc::{MessageStatusDetailRpc, ReportMessageWaitsRpc},
    owner_decision_rpc::RecordOwnerDecisionRpc,
    person_link_rpc::{
        CreateOrganizationWorkspaceRpc, DecidePersonApprovalRpc, EngineRepairRpc,
        FetchPersonInboxRpc, IssueMachineCapabilityTicketRpc, ListOrganizationMachinesRpc,
        ListOrganizationWorkspacesRpc, ListPersonApprovalsRpc, ListPersonSessionsRpc,
        ListThreadPostsRpc, ListWorkspaceThreadsRpc, LookupOrganizationWorkspaceRpc,
        OrganizationTicketSigningKeysRpc, PersonSessionApprovalRpc, PostToThreadRpc,
        ReadOrganizationChangeRecordsRpc, ReadPersonApprovalRpc,
        RevokeOrganizationMachineEnrollmentRpc, SendPersonDirectNudgeRpc,
        SetMachineWorkspaceAllowanceRpc, UpdateOrgWorkspaceSettingsRpc, WorkspaceBotRpc,
        WorkspaceCollaborationRpc, WorkspaceJoinRequestRpc, WorkspaceMembershipRpc,
    },
    schedule_rpc::{ReportScheduleRunOutcomeRpc, ScheduleCommandRpc, StartScheduleRunRpc},
    session_action_approval_rpc::{SessionActionApprovalRpc, SessionAdmissionApprovedRpc},
    session_create_rpc::{CreateSessionRpc, ExecuteCreateSessionRpc},
    session_lifecycle_rpc::CheckSessionStartEligibilityRpc,
    session_lifecycle_rpc::{
        AuthorizeSessionReattachmentRpc, CloseSessionRpc, EndFleetSessionRpc,
        EndedSessionsSinceRpc, ListClosedMachineSessionsRpc, ReattachSessionRpc,
        RegisterFleetSessionRpc, ReopenSessionRpc, UpdateSessionTitleRpc,
    },
    session_remote_ops_rpc::{
        ControlRemoteSessionRpc, ControlSessionRpc, DeliverRemotePromptOutcomeRpc,
        ListWorkspaceSessionsRpc, PromptRemoteSessionRpc, PromptSessionRpc,
        ReadMachineSessionControlStateRpc, ReadPromptPartRpc, ReadRemotePromptPartRpc,
        ReportRemotePromptOutcomeRpc, StagePromptPartRpc, StageRemotePromptPartRpc,
    },
    wake_rpc::{WaitWakeFirstFireRpc, WakeCommandRpc},
};
use fleet_rpc::{Envelope, Rpc};
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{MapAccess, Visitor, value::MapAccessDeserializer},
};
use std::{fmt, marker::PhantomData};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum LinkCallRefusal {
    UnknownCall,
    WrongTarget,
    NotPermitted,
    /// The call's cause is advisory. The link close and the next refresh carry enrollment authority.
    AuthorityLapsed {
        cause: MachineLinkCloseCode,
    },
    /// The calling session's proof was refused. The machine link remains open.
    SessionProofNotAccepted,
    /// Central rolled back or declined to apply the call. The link remains open.
    CentralFault,
}

impl LinkCallRefusal {
    /// Only a lapsed link authority ends the physical socket after its refusal.
    #[must_use]
    pub const fn authority_close(self) -> Option<MachineLinkCloseCode> {
        match self {
            Self::AuthorityLapsed { cause } => Some(cause),
            Self::UnknownCall
            | Self::WrongTarget
            | Self::NotPermitted
            | Self::SessionProofNotAccepted
            | Self::CentralFault => None,
        }
    }
}

impl<'de> Deserialize<'de> for LinkCallRefusal {
    fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
        #[derive(Deserialize)]
        #[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
        enum NamedRefusal {
            UnknownCall {},
            WrongTarget {},
            NotPermitted {},
            AuthorityLapsed { cause: MachineLinkCloseCode },
            SessionProofNotAccepted {},
            CentralFault {},
        }
        Ok(match named_map(input)? {
            NamedRefusal::UnknownCall {} => Self::UnknownCall,
            NamedRefusal::WrongTarget {} => Self::WrongTarget,
            NamedRefusal::NotPermitted {} => Self::NotPermitted,
            NamedRefusal::SessionProofNotAccepted {} => Self::SessionProofNotAccepted,
            NamedRefusal::CentralFault {} => Self::CentralFault,
            NamedRefusal::AuthorityLapsed { cause } => Self::AuthorityLapsed { cause },
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize, schemars::JsonSchema)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
#[serde(bound(deserialize = "Reply: Deserialize<'de>"))]
#[cfg_attr(
    all(feature = "wire-export", not(target_arch = "wasm32")),
    derive(specta::Type)
)]
pub enum TypedCallResult<Reply> {
    Answered {
        #[serde(deserialize_with = "named_map")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            specta(type = Reply)
        )]
        reply: Reply,
    },
    Refused {
        #[serde(deserialize_with = "named_map")]
        #[cfg_attr(
            all(feature = "wire-export", not(target_arch = "wasm32")),
            specta(type = LinkCallRefusal)
        )]
        reason: LinkCallRefusal,
    },
}

mod registration {
    use super::{CentralCall, CentralCallReply, Envelope, MacCall, MacCallReply, Rpc};

    pub trait Binding<Marker: Rpc>: Sized {
        type ReplyFrame;

        fn wrap_request(envelope: Envelope<Marker::Target, Marker::Request>) -> Self;
        fn wrap_reply(envelope: Envelope<Marker::Target, Marker::Reply>) -> Self::ReplyFrame;
        fn take_reply(reply: Self::ReplyFrame) -> Option<Envelope<Marker::Target, Marker::Reply>>;
    }

    pub trait Central {}
    impl<Marker: Rpc> Central for Marker where
        CentralCall: Binding<Marker, ReplyFrame = CentralCallReply>
    {
    }

    pub trait Mac {}
    impl<Marker: Rpc> Mac for Marker where MacCall: Binding<Marker, ReplyFrame = MacCallReply> {}
}

/// A marker explicitly registered for calls to Central.
///
/// Implementing the generic RPC trait alone does not allow a link call.
/// ```compile_fail,E0277
/// use central_link_protocol::CentralLinkRpc;
/// use fleet_rpc::{Envelope, Rpc};
/// struct Unlisted;
/// impl Rpc for Unlisted {
///     type Target = u32;
///     type Request = u32;
///     type Reply = u32;
/// }
/// let _ = <Unlisted as CentralLinkRpc>::request(Envelope { target: 1, body: 2 });
/// ```
pub trait CentralLinkRpc: Rpc + registration::Central {
    fn request(envelope: Envelope<Self::Target, Self::Request>) -> CentralCall;
    fn reply(envelope: Envelope<Self::Target, Self::Reply>) -> CentralCallReply;
    fn take_reply(reply: CentralCallReply) -> Option<Envelope<Self::Target, Self::Reply>>;
}

/// A marker explicitly registered for calls from Central to a Mac.
pub trait MacLinkRpc: Rpc + registration::Mac {
    /// Pair a typed answer with the exact target received by the Mac.
    fn reply_to(target: Self::Target, body: Self::Reply) -> MacCallReply {
        Self::reply(Envelope { target, body })
    }
    fn request(envelope: Envelope<Self::Target, Self::Request>) -> MacCall;
    fn reply(envelope: Envelope<Self::Target, Self::Reply>) -> MacCallReply;
    fn take_reply(reply: MacCallReply) -> Option<Envelope<Self::Target, Self::Reply>>;
}

// A private marker can be registered without exposing it in the public variant type.
macro_rules! request_envelope {
    ($marker:path) => { Envelope<<$marker as Rpc>::Target, <$marker as Rpc>::Request> };
    ($marker:path, $target:ty, $request:ty, $reply:ty) => { Envelope<$target, $request> };
}

macro_rules! reply_envelope {
    ($marker:path) => { Envelope<<$marker as Rpc>::Target, <$marker as Rpc>::Reply> };
    ($marker:path, $target:ty, $request:ty, $reply:ty) => { Envelope<$target, $reply> };
}

macro_rules! register_calls {
    ($request:ident, $request_name:literal, $request_reader:ident, $reply:ident, $reply_name:literal, $reply_reader:ident, $protocol:ident; $(
        $(#[$condition:meta])* $name:literal => $variant:ident($marker:path $(, $target:ty, $body_type:ty, $reply_type:ty)?)
    ),* $(,)?) => {
        #[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
        #[serde(tag = "call", content = "envelope", deny_unknown_fields)]
        pub enum $request {
            $(
                $(#[$condition])*
                #[serde(rename = $name)]
                $variant(request_envelope!($marker $(, $target, $body_type, $reply_type)?)),
            )*
        }

        #[derive(Clone, Debug, Eq, PartialEq, Serialize, schemars::JsonSchema)]
        #[serde(tag = "call", content = "envelope", deny_unknown_fields)]
        pub enum $reply {
            $(
                $(#[$condition])*
                #[serde(rename = $name)]
                $variant(reply_envelope!($marker $(, $target, $body_type, $reply_type)?)),
            )*
        }

        #[derive(Deserialize)]
        #[serde(remote = $request_name, tag = "call", content = "envelope", deny_unknown_fields)]
        enum $request_reader {
            $(
                $(#[$condition])*
                #[serde(rename = $name)]
                $variant(request_envelope!($marker $(, $target, $body_type, $reply_type)?)),
            )*
        }

        #[derive(Deserialize)]
        #[serde(remote = $reply_name, tag = "call", content = "envelope", deny_unknown_fields)]
        enum $reply_reader {
            $(
                $(#[$condition])*
                #[serde(rename = $name)]
                $variant(reply_envelope!($marker $(, $target, $body_type, $reply_type)?)),
            )*
        }

        impl<'de> Deserialize<'de> for $request {
            fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
                struct NamedCall;
                impl<'de> Visitor<'de> for NamedCall {
                    type Value = $request;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("named call fields") }
                    fn visit_map<Fields: MapAccess<'de>>(self, fields: Fields) -> Result<Self::Value, Fields::Error> {
                        $request_reader::deserialize(MapAccessDeserializer::new(fields))
                    }
                }
                input.deserialize_map(NamedCall)
            }
        }

        impl<'de> Deserialize<'de> for $reply {
            fn deserialize<Input: Deserializer<'de>>(input: Input) -> Result<Self, Input::Error> {
                struct NamedReply;
                impl<'de> Visitor<'de> for NamedReply {
                    type Value = $reply;
                    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.write_str("named reply fields") }
                    fn visit_map<Fields: MapAccess<'de>>(self, fields: Fields) -> Result<Self::Value, Fields::Error> {
                        $reply_reader::deserialize(MapAccessDeserializer::new(fields))
                    }
                }
                input.deserialize_map(NamedReply)
            }
        }

        impl $request {
            fn recognizes(name: &str) -> bool {
                const NAMES: &[&str] = &[$($(#[$condition])* $name,)*];
                NAMES.contains(&name)
            }
        }

        impl<Marker: Rpc> $protocol for Marker
        where
            $request: registration::Binding<Marker, ReplyFrame = $reply>,
        {
            fn request(envelope: Envelope<Marker::Target, Marker::Request>) -> $request {
                < $request as registration::Binding<Marker> >::wrap_request(envelope)
            }

            fn reply(envelope: Envelope<Marker::Target, Marker::Reply>) -> $reply {
                < $request as registration::Binding<Marker> >::wrap_reply(envelope)
            }

            fn take_reply(reply: $reply) -> Option<Envelope<Marker::Target, Marker::Reply>> {
                < $request as registration::Binding<Marker> >::take_reply(reply)
            }
        }

        $(
            $(#[$condition])*
            impl registration::Binding<$marker> for $request {
                type ReplyFrame = $reply;

                fn wrap_request(envelope: Envelope<<$marker as Rpc>::Target, <$marker as Rpc>::Request>) -> Self {
                    $request::$variant(envelope)
                }

                fn wrap_reply(envelope: Envelope<<$marker as Rpc>::Target, <$marker as Rpc>::Reply>) -> $reply {
                    $reply::$variant(envelope)
                }

                #[expect(clippy::allow_attributes, reason = "the fallback is generated for all registry sizes")]
                #[allow(
                    unreachable_patterns,
                    clippy::match_wildcard_for_single_variants,
                    reason = "the registry generates a shared projection for one or many reply variants"
                )]
                fn take_reply(reply: $reply) -> Option<Envelope<<$marker as Rpc>::Target, <$marker as Rpc>::Reply>> {
                    match reply {
                        $reply::$variant(envelope) => Some(envelope),
                        _ => None,
                    }
                }
            }
        )*
    };
}

register_calls! {
    CentralCall, "CentralCall", CentralCallReader, CentralCallReply, "CentralCallReply", CentralCallReplyReader, CentralLinkRpc;
    "listOrganizationWorkspaces" => ListOrganizationWorkspaces(ListOrganizationWorkspacesRpc),
    "createOrganizationWorkspace" => CreateOrganizationWorkspace(CreateOrganizationWorkspaceRpc),
    "lookupOrganizationWorkspace" => LookupOrganizationWorkspace(LookupOrganizationWorkspaceRpc),
    "organizationTicketSigningKeys" => OrganizationTicketSigningKeys(OrganizationTicketSigningKeysRpc),
    "readOrganizationChangeRecords" => ReadOrganizationChangeRecords(ReadOrganizationChangeRecordsRpc),
    "revokeOrganizationMachineEnrollment" => RevokeOrganizationMachineEnrollment(RevokeOrganizationMachineEnrollmentRpc),
    "engineRepair" => EngineRepair(EngineRepairRpc),
    "listMachineHarnessSnapshots" => ListMachineHarnessSnapshots(ListMachineHarnessSnapshotsRpc),
    "setMachineProfilePolicy" => SetMachineProfilePolicy(SetMachineProfilePolicyRpc),
    "machineOnboarding" => MachineOnboarding(MachineOnboardingRpc),
    "readWorkspaceHarnessUsage" => ReadWorkspaceHarnessUsage(ReadWorkspaceHarnessUsageRpc),
    "workspaceExtensions" => WorkspaceExtensions(WorkspaceExtensionsRpc),
    "registerMachineHandoffKey" => RegisterMachineHandoffKey(RegisterMachineHandoffKeyRpc),
    "publishMachineHarnessSnapshot" => PublishMachineHarnessSnapshot(PublishMachineHarnessSnapshotRpc),
    "reportMachineOnboardingChallenge" => ReportMachineOnboardingChallenge(ReportMachineOnboardingChallengeRpc),
    "settleMachineOnboardingCeremony" => SettleMachineOnboardingCeremony(SettleMachineOnboardingCeremonyRpc),
    "reportWorkspaceExtensionProjection" => ReportWorkspaceExtensionProjection(ReportWorkspaceExtensionProjectionRpc),
    "listOrganizationMachines" => ListOrganizationMachines(ListOrganizationMachinesRpc),
    "setMachineWorkspaceAllowance" => SetMachineWorkspaceAllowance(SetMachineWorkspaceAllowanceRpc),
    "listPersonApprovals" => ListPersonApprovals(ListPersonApprovalsRpc),
    "readPersonApproval" => ReadPersonApproval(ReadPersonApprovalRpc),
    "decidePersonApproval" => DecidePersonApproval(DecidePersonApprovalRpc),
    "recordOwnerDecision" => RecordOwnerDecision(RecordOwnerDecisionRpc),
    "workspaceCollaboration" => WorkspaceCollaboration(WorkspaceCollaborationRpc),
    "workspaceBot" => WorkspaceBot(WorkspaceBotRpc),
    "workspaceMembership" => WorkspaceMembership(WorkspaceMembershipRpc),
    "workspaceJoinRequest" => WorkspaceJoinRequest(WorkspaceJoinRequestRpc),
    "updateOrgWorkspaceSettings" => UpdateOrgWorkspaceSettings(UpdateOrgWorkspaceSettingsRpc),
    "personSessionApproval" => PersonSessionApproval(PersonSessionApprovalRpc),
    "listPersonSessions" => ListPersonSessions(ListPersonSessionsRpc),
    "issueMachineCapabilityTicket" => IssueMachineCapabilityTicket(IssueMachineCapabilityTicketRpc),
    "listWorkspaceThreads" => ListWorkspaceThreads(ListWorkspaceThreadsRpc),
    "listThreadPosts" => ListThreadPosts(ListThreadPostsRpc),
    "postToThread" => PostToThread(PostToThreadRpc),
    "fetchPersonInbox" => FetchPersonInbox(FetchPersonInboxRpc),
    "sendPersonDirectNudge" => SendPersonDirectNudge(SendPersonDirectNudgeRpc),
    "sessionActionApproval" => SessionActionApproval(SessionActionApprovalRpc),
    "registerRun" => RegisterRun(RegisterRunRpc),
    "raise" => Raise(RaiseApprovalRpc),
    "stop" => Stop(StopApprovalRpc),
    "listApprovalsForSession" => ListApprovalsForSession(ListApprovalsForSessionRpc),
    "readApprovalForSession" => ReadApprovalForSession(ReadApprovalForSessionRpc),
    "decideApprovalAsSession" => DecideApprovalAsSession(DecideApprovalAsSessionRpc),
    "passOnApproval" => PassOnApproval(PassOnApprovalForSessionRpc),
    "readMachineWorkspaces" => ReadMachineWorkspaces(ReadMachineWorkspacesRpc),
    "checkSessionStartEligibility" => CheckSessionStartEligibility(CheckSessionStartEligibilityRpc),
    "registerFleetSession" => RegisterFleetSession(RegisterFleetSessionRpc),
    "closeSession" => CloseSession(CloseSessionRpc),
    "reopenSession" => ReopenSession(ReopenSessionRpc),
    "listClosedMachineSessions" => ListClosedMachineSessions(ListClosedMachineSessionsRpc),
    "endFleetSession" => EndFleetSession(EndFleetSessionRpc),
    "endedSessionsSince" => EndedSessionsSince(EndedSessionsSinceRpc),
    "updateSessionTitle" => UpdateSessionTitle(UpdateSessionTitleRpc),
    "listWorkspaceSessions" => ListWorkspaceSessions(ListWorkspaceSessionsRpc),
    "controlRemoteSession" => ControlRemoteSession(ControlRemoteSessionRpc),
    "readMachineSessionControlState" => ReadMachineSessionControlState(ReadMachineSessionControlStateRpc),
    "stageRemotePromptPart" => StageRemotePromptPart(StageRemotePromptPartRpc),
    "promptRemoteSession" => PromptRemoteSession(PromptRemoteSessionRpc),
    "readRemotePromptPart" => ReadRemotePromptPart(ReadRemotePromptPartRpc),
    "reportRemotePromptOutcome" => ReportRemotePromptOutcome(ReportRemotePromptOutcomeRpc),
    "createSession" => CreateSession(CreateSessionRpc),
    "authorizeSessionReattachment" => AuthorizeSessionReattachment(AuthorizeSessionReattachmentRpc),
    "reattachSession" => ReattachSession(ReattachSessionRpc),
    "scheduleCommand" => ScheduleCommand(ScheduleCommandRpc),
    "reportScheduleRunOutcome" => ReportScheduleRunOutcome(ReportScheduleRunOutcomeRpc),
    "reportMessageWaits" => ReportMessageWaits(ReportMessageWaitsRpc),
    "messageStatusDetail" => MessageStatusDetail(MessageStatusDetailRpc),
    "wakeCommand" => WakeCommand(WakeCommandRpc),
    "waitWakeFirstFire" => WaitWakeFirstFire(WaitWakeFirstFireRpc),
    "keepWarmCommand" => KeepWarmCommand(KeepWarmCommandRpc),
    "mcpPerson" => McpPerson(McpPersonRpc),
}

register_calls! {
    MacCall, "MacCall", MacCallReader, MacCallReply, "MacCallReply", MacCallReplyReader, MacLinkRpc;
    "applyMachineProfilePolicy" => ApplyMachineProfilePolicy(ApplyMachineProfilePolicyRpc),
    "beginMachineOnboarding" => BeginMachineOnboarding(BeginMachineOnboardingRpc),
    "submitMachineOnboardingEnvelope" => SubmitMachineOnboardingEnvelope(SubmitMachineOnboardingEnvelopeRpc),
    "cancelMachineOnboarding" => CancelMachineOnboarding(CancelMachineOnboardingRpc),
    "syncWorkspaceExtensions" => SyncWorkspaceExtensions(SyncWorkspaceExtensionsRpc),
    "deliverEnding" => DeliverEnding(DeliverEndingRpc),
    "approvalNotice" => ApprovalNotice(ApprovalNoticeRpc),
    "startScheduleRun" => StartScheduleRun(StartScheduleRunRpc, crate::schedule_rpc::ScheduleRunTarget, crate::schedule_rpc::StartScheduleRun, crate::schedule_rpc::StartScheduleRunReceipt),
    "controlSession" => ControlSession(ControlSessionRpc),
    "promptSession" => PromptSession(PromptSessionRpc),
    "stagePromptPart" => StagePromptPart(StagePromptPartRpc),
    "readPromptPart" => ReadPromptPart(ReadPromptPartRpc),
    "deliverRemotePromptOutcome" => DeliverRemotePromptOutcome(DeliverRemotePromptOutcomeRpc),
    "createSession" => CreateSession(ExecuteCreateSessionRpc),
    "sessionAdmissionApproved" => SessionAdmissionApproved(SessionAdmissionApprovedRpc),
    #[cfg(any(test, feature = "test-support"))] "macProbe" => MacProbe(test_calls::MacProbe),
}

impl CentralCall {
    /// Calls that await a Mac must leave the socket reader free to receive its reply.
    #[must_use]
    pub const fn runs_off_socket_loop(&self) -> bool {
        match self {
            Self::CreateSession(_)
            | Self::ControlRemoteSession(_)
            | Self::StageRemotePromptPart(_)
            | Self::PromptRemoteSession(_)
            | Self::ReadRemotePromptPart(_)
            | Self::SetMachineProfilePolicy(_)
            | Self::MachineOnboarding(_)
            | Self::WorkspaceExtensions(_)
            | Self::ReportRemotePromptOutcome(_) => true,
            Self::ListOrganizationWorkspaces(_)
            | Self::CreateOrganizationWorkspace(_)
            | Self::LookupOrganizationWorkspace(_)
            | Self::OrganizationTicketSigningKeys(_)
            | Self::ReadOrganizationChangeRecords(_)
            | Self::RevokeOrganizationMachineEnrollment(_)
            | Self::EngineRepair(_)
            | Self::ListOrganizationMachines(_)
            | Self::SetMachineWorkspaceAllowance(_)
            | Self::ListPersonApprovals(_)
            | Self::ReadPersonApproval(_)
            | Self::DecidePersonApproval(_)
            | Self::RecordOwnerDecision(_)
            | Self::WorkspaceCollaboration(_)
            | Self::WorkspaceBot(_)
            | Self::WorkspaceMembership(_)
            | Self::WorkspaceJoinRequest(_)
            | Self::UpdateOrgWorkspaceSettings(_)
            | Self::PersonSessionApproval(_)
            | Self::ListPersonSessions(_)
            | Self::IssueMachineCapabilityTicket(_)
            | Self::ListWorkspaceThreads(_)
            | Self::ListThreadPosts(_)
            | Self::PostToThread(_)
            | Self::FetchPersonInbox(_)
            | Self::SendPersonDirectNudge(_)
            | Self::SessionActionApproval(_)
            | Self::RegisterRun(_)
            | Self::Raise(_)
            | Self::Stop(_)
            | Self::ListApprovalsForSession(_)
            | Self::ReadApprovalForSession(_)
            | Self::DecideApprovalAsSession(_)
            | Self::PassOnApproval(_)
            | Self::ReadMachineWorkspaces(_)
            | Self::CheckSessionStartEligibility(_)
            | Self::RegisterFleetSession(_)
            | Self::CloseSession(_)
            | Self::ReopenSession(_)
            | Self::ListClosedMachineSessions(_)
            | Self::EndFleetSession(_)
            | Self::EndedSessionsSince(_)
            | Self::UpdateSessionTitle(_)
            | Self::ListWorkspaceSessions(_)
            | Self::ReadMachineSessionControlState(_)
            | Self::AuthorizeSessionReattachment(_)
            | Self::ReattachSession(_)
            | Self::ScheduleCommand(_)
            | Self::ReportScheduleRunOutcome(_)
            | Self::ReportMessageWaits(_)
            | Self::MessageStatusDetail(_)
            | Self::WakeCommand(_)
            | Self::WaitWakeFirstFire(_)
            | Self::KeepWarmCommand(_)
            | Self::ListMachineHarnessSnapshots(_)
            | Self::ReadWorkspaceHarnessUsage(_)
            | Self::RegisterMachineHandoffKey(_)
            | Self::PublishMachineHarnessSnapshot(_)
            | Self::ReportMachineOnboardingChallenge(_)
            | Self::SettleMachineOnboardingCeremony(_)
            | Self::ReportWorkspaceExtensionProjection(_)
            | Self::McpPerson(_) => false,
        }
    }
}

impl MacCall {
    /// The announceable call kind for a production call, or `None` for test-only calls.
    #[must_use]
    pub const fn announceable_kind(&self) -> Option<crate::MacCallKind> {
        match self {
            Self::ApplyMachineProfilePolicy(_) => {
                Some(crate::MacCallKind::ApplyMachineProfilePolicy)
            }
            Self::BeginMachineOnboarding(_) => Some(crate::MacCallKind::BeginMachineOnboarding),
            Self::SubmitMachineOnboardingEnvelope(_) => {
                Some(crate::MacCallKind::SubmitMachineOnboardingEnvelope)
            }
            Self::CancelMachineOnboarding(_) => Some(crate::MacCallKind::CancelMachineOnboarding),
            Self::SyncWorkspaceExtensions(_) => Some(crate::MacCallKind::SyncWorkspaceExtensions),
            Self::DeliverEnding(_) => Some(crate::MacCallKind::DeliverEnding),
            Self::ApprovalNotice(_) => Some(crate::MacCallKind::ApprovalNotice),
            Self::StartScheduleRun(_) => Some(crate::MacCallKind::StartScheduleRun),
            Self::ControlSession(_) => Some(crate::MacCallKind::ControlSession),
            Self::PromptSession(_) => Some(crate::MacCallKind::PromptSession),
            Self::StagePromptPart(_) => Some(crate::MacCallKind::StagePromptPart),
            Self::ReadPromptPart(_) => Some(crate::MacCallKind::ReadPromptPart),
            Self::DeliverRemotePromptOutcome(_) => {
                Some(crate::MacCallKind::DeliverRemotePromptOutcome)
            }
            Self::CreateSession(_) => Some(crate::MacCallKind::CreateSession),
            Self::SessionAdmissionApproved(_) => Some(crate::MacCallKind::SessionAdmissionApproved),
            #[cfg(any(test, feature = "test-support"))]
            Self::MacProbe(_) => None,
        }
    }
}

#[cfg(any(test, feature = "test-support"))]
#[path = "mac_probe_rpc.rs"]
pub mod test_calls;

pub(crate) fn named_map<'de, Input: Deserializer<'de>, Value: Deserialize<'de>>(
    input: Input,
) -> Result<Value, Input::Error> {
    struct NamedMap<Value>(PhantomData<Value>);

    impl<'de, Value: Deserialize<'de>> Visitor<'de> for NamedMap<Value> {
        type Value = Value;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("named fields")
        }

        fn visit_map<Fields: MapAccess<'de>>(self, fields: Fields) -> Result<Value, Fields::Error> {
            Value::deserialize(MapAccessDeserializer::new(fields))
        }
    }

    input.deserialize_map(NamedMap(PhantomData))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ReceivedCallHeader {
    call: String,
    #[serde(rename = "envelope")]
    _envelope: Envelope<serde::de::IgnoredAny, serde::de::IgnoredAny>,
}

#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum UnregisteredCallWire {
    CallCentral {
        correlation_id: CorrelationId,
        #[serde(deserialize_with = "named_map")]
        request: ReceivedCallHeader,
    },
    CallMac {
        correlation_id: CorrelationId,
        #[serde(deserialize_with = "named_map")]
        request: ReceivedCallHeader,
    },
}

/// Recover a correlation only from the exact, named call wrapper of an unknown call.
/// This never makes an unknown name available as a sendable frame.
pub(crate) fn unregistered_call(text: &str) -> Option<(FrameDirection, CorrelationId)> {
    let mut parser = serde_json::Deserializer::from_str(text);
    let call = named_map::<_, UnregisteredCallWire>(&mut parser).ok()?;
    parser.end().ok()?;
    match call {
        UnregisteredCallWire::CallCentral {
            correlation_id,
            request,
        } => (!CentralCall::recognizes(&request.call))
            .then_some((FrameDirection::ToCentral, correlation_id)),
        UnregisteredCallWire::CallMac {
            correlation_id,
            request,
        } => (!MacCall::recognizes(&request.call))
            .then_some((FrameDirection::ToRouter, correlation_id)),
    }
}

#[cfg(test)]
#[path = "link_typed_calls_test.rs"]
mod tests;
