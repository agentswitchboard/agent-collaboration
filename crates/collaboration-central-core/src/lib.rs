//! One asynchronous application core shared by every runtime.
#![forbid(unsafe_code)]

mod engine;
/// Test support: the engine's alarm-input aggregate, one row of
/// `(on_grid_due, legacy_due)` in UTC milliseconds or NULL.
#[cfg(feature = "test-support")]
pub const ENGINE_ALARM_INPUTS: &str = engine::query_registry::ALARM_INPUTS;
#[cfg(feature = "test-support")]
pub mod engine_owed_probe;
#[cfg(feature = "test-support")]
pub mod engine_probe;
mod engine_wiring;
pub mod identity_contract;
#[cfg(feature = "test-support")]
pub mod signin_test_observation;
#[cfg(feature = "test-support")]
pub mod storage_conformance;
#[cfg(feature = "test-support")]
pub mod storage_secret_scanner;

pub use fleet_machine_login::link_authority::{
    ValidatedMachineConnection, recheck_lent_link_authority,
};
pub use fleet_machine_login::link_transitions::{
    MachineTokenRenewalRefusal, RenewedMachineConnection,
};
mod machine_connection_admission;
mod machine_login_plans;
mod remote_create_transport;
mod typed_link_application;
mod typed_link_dispatch;
pub use remote_create_transport::{
    NoRemoteCreateMacTransport, REMOTE_CREATE_CALL_TIMEOUT, RemoteCreateExecuteFuture,
    RemoteCreateLookupFuture, RemoteCreateMacTransport, RemoteCreateTransportError,
};
#[cfg(feature = "test-support")]
pub use typed_link_application::FixtureApprovalDecision;
pub use typed_link_application::{
    AdmittedPersonSessionControl, AppliedApprovalDeadline, CentralCallDispatch, CentralCallWork,
    CentralLinkDispatcher, CommittedEnrollmentEnd, LinkCallCompletion, MovedSessionBacklog,
    OwnerCreateAuthority, OwnerReattachAuthority, PersonCreateSessionOutcome, PersonCreatedSession,
    SessionStandingsFuture, TypedCallCarrier, approval_holder_call_binds_socket,
    is_approval_holder_call,
};
pub use typed_link_dispatch::{
    DispatchedCentralCall, MacCallResult, TYPED_LINK_CALL_TIMEOUT, TargetCheckedCentralCall,
    TypedCentralCallDispatch, dispatch_fallible_central_call,
    dispatch_fallible_correlated_central_call, dispatch_registered_central_call, finish_mac_call,
};
#[cfg(feature = "test-support")]
mod machine_login_test_control;
pub use machine_connection_admission::{
    MachineLinkAdmission, MachineLinkRequestAuthority, RenewalTermination, project_renewal_refusal,
};
mod person_direct_send_boundary;
mod workspace_bot_boundary;
mod workspace_bot_requests;
mod workspace_bot_store;
mod workspace_caller;
pub use fleet_workspace_access::ActorIdentityPlan;
pub use workspace_caller::PersonActorPlanFuture;
pub use workspace_caller::{CheckedRequestSession, SessionAdmissionFuture, WorkspaceCaller};
mod governance_list_turn;
mod workspace_collaboration_checkpoints;
mod workspace_collaboration_requests;
mod workspace_collaboration_store;
#[cfg(feature = "test-support")]
pub use governance_list_turn::GovernanceExpiryHold;
mod organization_request_replay;
mod workspace_governance;
mod workspace_governance_store;
pub use workspace_governance_store::GovernanceCaller;
#[cfg(feature = "test-support")]
pub use workspace_governance_store::workspace_access::read_active_workspace_roles;
#[cfg(feature = "test-support")]
pub const LIST_SHARED_THREADS_BY_INVITED_SQL: &str =
    workspace_collaboration_store::LIST_SHARED_THREADS_BY_INVITED_SQL;
#[cfg(feature = "test-support")]
pub const LIST_SHARED_THREADS_BY_INVITED_AFTER_SQL: &str =
    workspace_collaboration_store::LIST_SHARED_THREADS_BY_INVITED_AFTER_SQL;
mod live_changes;
pub use live_changes::{EventScope, LiveChangeNoticeSink, LiveChanges};
mod workspace_runtime;
#[cfg(feature = "test-support")]
pub use machine_login_test_control::{MachineLoginControl, machine_login_control};
pub use workspace_runtime::mcp_portal_entry::McpPortalEntryAnswer;
pub use workspace_runtime::{CommittedSessionAdmissionApproval, WorkspaceRuntime};
mod applying_request_failure;
mod organization_workspace_plans;
mod organization_workspace_reads;
mod workspace_directory_requests;
mod workspace_item_reads;
mod workspace_read_queries;
mod workspace_view_queries;
pub use applying_request_failure::ApplyingRequestFailure;
mod workspace_request_gate;
mod workspace_request_reply;
mod workspace_request_status;
mod workspace_rule_dispatch;
mod workspace_rule_inputs;
mod workspace_thread_post_join;

mod central_mail_requests;
mod central_request_targets;
mod central_statement_values;
mod central_timer_plans;
mod central_timers;
mod direct_send_requests;
mod display_actors;
mod mail_delivery_authority;
mod mail_receipt_outcome;
mod mail_receipt_settlement;
pub use mail_receipt_outcome::{
    MailReceiptBatchSettlement, MailReceiptItemOutcome, MailReceiptSettlementItem,
};
pub mod mcp_control_plane;
pub mod welcome_scan_policy;
pub use fleet_mail::{
    direct_store_reads::message_status_detail, direct_store_writes::report_message_waits,
};
pub use mail_delivery_authority::{MailRefillOutcome, PreparedMailOffer};
mod notice_mailbox;
mod s4a_wake_composition;
#[cfg(feature = "test-support")]
pub use s4a_wake_composition::S4aWakeCommand;
#[cfg(feature = "test-support")]
pub use s4a_wake_composition::fail_receipt_batch_after_first_step;
pub use s4a_wake_composition::{
    ExpiredWakeMail, RejectedS4aDue, S4aDueApplied, S4aDueKind, S4aDueRollback, S4aDueWork,
    S4aWakeTransactions, apply_receipt_batch_with_wakes,
};
mod keep_warm_calls;
mod s4a_wake_session_calls;
pub use keep_warm_calls::{apply_keep_warm_command, apply_keep_warm_for_registered_session};
mod s4b_schedule_composition;
pub use fleet_schedules::FreshLaunchFacts;
#[cfg(feature = "test-support")]
pub use s4b_schedule_composition::S4bScheduleCommand;
pub use s4b_schedule_composition::{
    FailedScheduleStart, ReconnectSchedules, RejectedS4bDue, S4bDueApplied, S4bDueKind,
    S4bDueRollback, S4bDueWork, S4bScheduleTransactions, ScheduleStartWriteCheck,
};
pub use s4b_schedule_composition::{PendingScheduleLaunch, ScheduleGrantIssuer};
mod s4b_schedule_session_calls;
pub use fleet_schedules::AdmittedScheduleRecipient;
pub use s4a_wake_session_calls::{apply_session_wake_command, observe_session_first_fire};
pub use s4b_schedule_session_calls::{apply_schedule_run_report, apply_session_schedule_command};
mod workspace_drain;
pub use workspace_drain::DrainResult;
mod central_organization_identity;
pub use central_organization_identity::{
    CentralOrganizationIdentity, prepare_central_alarm, read_central_organization,
};
mod central_mail_time;
pub use central_mail_time::MAX_ALARM_UNIX_MILLIS;

// Sign-in authority on the org-scoped statement runtime.
pub mod organization_authority;
pub mod person_request;
mod sign_in_trust_settings;
pub use sign_in_trust_settings::SignInTrustSettings;
mod authorization_revision_plans;
#[cfg(feature = "test-support")]
mod engine_admin_fixture;
mod engine_admin_types;
mod organization_admin_contract;
mod organization_authority_cache;
mod organization_engine_admin_plans;
#[cfg(feature = "test-support")]
pub use engine_admin_fixture::{EngineAdminControl, fixture_engine_admin};
#[cfg(feature = "test-support")]
pub use engine_admin_types::EngineAttemptAction;
mod organization_provisioning_plans;
mod organization_signin_http;
mod organization_signin_port;
mod person_approval_application;
#[cfg(test)]
mod person_approval_reply_test;
pub use person_approval_application::{
    AppliedPersonApproval, PersonApprovalAnswer, PersonApprovalApplication,
    PersonApprovalTransactions,
};
mod private_machine_revocation;
pub use organization_admin_contract::*;
pub use organization_signin_http::{organization_signin_router, take_http_after_reply};
pub use organization_signin_port::OrganizationSignInPort;
mod mcp_portal_http;
pub use mcp_portal_http::{McpPortalPort, mcp_portal_router};

#[cfg(test)]
#[cfg(all(feature = "wire-export", not(target_arch = "wasm32")))]
mod signin_wire_export_test;

pub mod central_link_gate;
mod person_event;
mod person_link_admission;
mod person_session_reads;
pub use central_person_link::{
    PersonClientType, PersonConnectionRegistry, PersonConnectionState, PersonFrame, PersonRevision,
    PersonSocketAttachment, dispatch as dispatch_person_frame, granted_live_topics,
};
pub use person_link_admission::{
    AdmittedPersonAutomation, PersonLinkAdmission, PersonLinkReply, PersonSocketRegistration,
};
pub mod kek_ledger;
pub mod organization_roster;
pub mod organization_roster_http;
#[cfg(test)]
mod registry_test_store;
pub use organization_roster_http::{
    OrganizationRosterHttpError, OrganizationRosterHttpPort, handle_organization_roster_body,
    organization_roster_router,
};
pub mod org_kek_fence;
mod owner_decision_application;
#[path = "retention/retained_owner_proposal.rs"]
mod retained_owner_proposal;
pub mod ticket_authority_feed;
mod ticket_authority_runtime;
pub mod ticket_key_custody;
mod ticket_key_custody_issuance;
mod ticket_key_custody_lifecycle;
pub mod ticket_key_custody_owner_ops;
mod ticket_key_custody_sql;
mod ticket_key_custody_types;
pub mod ticket_key_envelope;
