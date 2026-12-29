//! The session supervisor's port to a harness connection.

use collaboration_protocol::{OperationId, ProviderBindingIdentity};
use provider_session_machines::{ProviderSettingKind, session_owner::RequestFuture};
use session_event_model::{
    CapabilityReport, ExternalProviderApprovalRefusalReason, PreparedPrompt, ProviderTurnInput,
};
use std::sync::Arc;
use switchboard_session_payloads::side_question::{SideQuestionRefusalReason, SideQuestionReply};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use crate::{
    session_owner_ingress::SessionOwnerIngress,
    session_owner_lifecycle_reports::SessionHarnessProvider,
};

pub use switchboard_harness_contracts::{ForkOpening, ForkReply};
pub type ForkCustodyHook = Box<dyn FnOnce(String) -> RequestFuture<'static, bool> + Send>;

/// One harness connection, as the supervisor uses it.
pub trait HarnessConnection: Send + Sync {
    fn run_ephemeral_side_question(
        &self,
        _opening: ForkOpening,
        _question: String,
        _timeout: std::time::Duration,
        _cancel: tokio_util::sync::CancellationToken,
        _on_forked: ForkCustodyHook,
        _on_deleted: ForkCustodyHook,
    ) -> RequestFuture<'_, SideQuestionReply> {
        Box::pin(async {
            SideQuestionReply::Refused {
                reason: SideQuestionRefusalReason::NotOfferedByAgent,
            }
        })
    }
    fn delete_ephemeral_fork(&self, _id: String) -> RequestFuture<'_, bool> {
        Box::pin(async { false })
    }
    fn fork_session(&self, _opening: ForkOpening) -> RequestFuture<'_, ForkReply> {
        Box::pin(async { ForkReply::Unsupported })
    }
    fn discard_fork(&self, _id: String) -> RequestFuture<'_, ()> {
        Box::pin(async {})
    }
    /// The provider the supervisor's session door binds each session through.
    fn session_provider(&self, tasks: TaskTracker) -> Arc<SessionHarnessProvider>;

    /// The connection advertisement overlaid with the session's negotiated values.
    fn capabilities(
        &self,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, CapabilityReport>;

    /// Shape and check a caller's input for this harness.
    fn prepare_prompt(
        &self,
        input: ProviderTurnInput,
        observed: Option<CapabilityReport>,
    ) -> RequestFuture<'_, Result<PreparedPrompt, PromptRefusal>>;

    fn take_permission_refusal(
        &self,
        operation: &OperationId,
    ) -> Option<ExternalProviderApprovalRefusalReason>;
    fn reuses_setting_confirmation(&self, kind: ProviderSettingKind) -> bool;
    fn ended_on_oversized_message(&self) -> bool;
    /// Reports authoritative close of one exact session run to the ACP approval bridge.
    fn notify_session_closed_for_run(
        &self,
        _provider_session_id: &str,
        _incarnation: provider_session_machines::session_owner::OwnerIncarnation,
        _generation: provider_session_machines::SessionGeneration,
    ) {
    }
    /// Reports whole-session close (only when Central itself settled the session across all runs).
    fn notify_session_closed(&self, _provider_session_id: &str) {}
    fn shutdown(&self) -> RequestFuture<'_, ConnectionShutdown>;
}

/// Why prompt preparation refused before the harness received a request.
#[derive(Debug, Eq, PartialEq)]
pub enum PromptRefusal {
    Selection {
        kind: PromptSelectionRefusal,
        message: String,
    },
    UnsupportedContent {
        content_type: &'static str,
    },
    Unclassified,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PromptSelectionRefusal {
    InvalidSelection,
    MalformedMetadata,
    Unsupported,
    SourceUnavailable,
}

pub enum ConnectionShutdown {
    Stopped,
    OwnerFailedToJoin,
}

impl ConnectionShutdown {
    /// Log a stop that did not end cleanly, under the name of what was stopped.
    pub fn logged(self, program: impl std::fmt::Display) -> Self {
        if matches!(self, Self::OwnerFailedToJoin) {
            tracing::warn!(
                %program,
                reason = "a task that owned its connection failed",
                "a program did not stop cleanly"
            );
        }
        self
    }
}

#[cfg(any(test, feature = "test-support"))]
pub type FixtureOwnerDoorSlot =
    Arc<std::sync::OnceLock<Arc<crate::session_owner_door::SessionOwnerDoor>>>;

#[cfg(any(test, feature = "test-support"))]
#[derive(Default)]
pub struct HarnessConnectionTestSupport {
    pub hold_writer_capacity: Option<Arc<crate::session_owner_door::HoldProviderWriterCapacity>>,
    pub preparation_fixture: Arc<crate::session_owner_preparation_fixture::PreparationFixture>,
    pub owner_door_slot: FixtureOwnerDoorSlot,
}

pub struct ExternalProviderBinding {
    pub(super) account_reports: Option<super::account_doors::AccountReports>,
    pub(super) profile: Option<Arc<dyn super::account_doors::DoorProfile>>,
    pub(super) boot: Option<super::account_doors::PoolBoot>,
    pub(super) install_approval: InstallApproval,
    pub(super) identity: ProviderBindingIdentity,
    pub(super) connection: Arc<dyn HarnessConnection>,
    pub(super) retirement: CancellationToken,
    pub(super) ingress: Arc<SessionOwnerIngress>,
    #[cfg(any(test, feature = "test-support"))]
    pub(super) test_support: HarnessConnectionTestSupport,
    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
    pub(super) work_observer: Option<
        Arc<dyn switchboard_harness_shared_mechanics::work_observation::WorkObservationSink>,
    >,
}

impl ExternalProviderBinding {
    pub fn with_account_reports(
        mut self,
        report: Option<super::account_doors::AccountReports>,
    ) -> Self {
        self.account_reports = report;
        self
    }

    /// Feature unification can enable controller fixtures without enabling Host fixtures.
    pub fn new(
        identity: ProviderBindingIdentity,
        connection: Arc<dyn HarnessConnection>,
        ingress: Arc<SessionOwnerIngress>,
        retirement: CancellationToken,
        profile: Option<Arc<dyn super::account_doors::DoorProfile>>,
        boot: Option<super::account_doors::PoolBoot>,
        install_approval: InstallApproval,
    ) -> Self {
        Self {
            identity,
            connection,
            ingress,
            retirement,
            profile,
            boot,
            install_approval,
            account_reports: None,
            #[cfg(any(test, feature = "test-support"))]
            test_support: HarnessConnectionTestSupport::default(),
            #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
            work_observer: None,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub fn with_test_support(mut self, support: HarnessConnectionTestSupport) -> Self {
        self.test_support = support;
        self
    }

    #[cfg(all(debug_assertions, unix, feature = "harness-work-observation"))]
    pub fn with_work_observer(
        mut self,
        observer: Arc<
            dyn switchboard_harness_shared_mechanics::work_observation::WorkObservationSink,
        >,
    ) -> Self {
        self.work_observer = Some(observer);
        self
    }
}

pub type InstallApproval = Arc<dyn Fn(&crate::session_owner_door::SessionOwnerDoor) + Send + Sync>;
