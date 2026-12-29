//! Core's closed admin kind registry and discard routing.
use crate::{WorkspaceRuntime, engine_admin_types::EngineKindName};
use central_storage::StoreFailure;
use fleet_engine::{
    AdminMachineKindRegistry, AttemptRefusal, DiscardOutcome, PreparedAttemptDiscard,
};
use fleet_runtime_ports::{CentralStore, WorkspaceStores};
use fleet_schedules::automation_finish_store;
use fleet_timer_policy::FinishEvent;
use fleet_wakes::wake_finish_store;

/// Every kind health lists, zeros included. `engine_source` rows are the due-list
/// control subjects; each notice window and workspace drain is its own subject.
const ENGINE_KINDS: &[(&str, EngineKindName)] = &[
    ("s4a_wake", EngineKindName::S4aWake),
    ("s4a_wake_delivery", EngineKindName::S4aWakeDelivery),
    ("wake_timer", EngineKindName::WakeTimer),
    ("automation_timer", EngineKindName::AutomationTimer),
    ("direct_message", EngineKindName::DirectMessage),
    ("system_message_expiry", EngineKindName::SystemMessageExpiry),
    ("notice_window", EngineKindName::NoticeWindow),
    ("s4b_schedule", EngineKindName::S4bSchedule),
    ("s4b_schedule_run", EngineKindName::S4bScheduleRun),
    ("workspace_drain", EngineKindName::WorkspaceDrain),
    ("engine_source", EngineKindName::EngineSource),
];
/// Test machines' records exist only in test-support stores and are hidden from production administration.
#[cfg(feature = "test-support")]
const HIDDEN_KINDS: &[&str] = &["engine_probe", "owed_reply"];
#[cfg(not(feature = "test-support"))]
const HIDDEN_KINDS: &[&str] = &[];

pub(crate) const KIND_REGISTRY: AdminMachineKindRegistry<'static, EngineKindName> =
    AdminMachineKindRegistry {
        visible_machine_kinds: ENGINE_KINDS,
        hidden_machine_kind_tags: HIDDEN_KINDS,
    };

pub(crate) async fn finish_registered_discard<H: CentralStore, S: WorkspaceStores>(
    registered: PreparedAttemptDiscard<'_, WorkspaceRuntime<H, S>>,
) -> Result<DiscardOutcome, StoreFailure> {
    match registered.admin_machine_kind() {
        EngineKindName::WakeTimer => {
            registered
                .commit_subject_discard::<fleet_wakes::WakeFinish, _>(
                    wake_finish_store(),
                    FinishEvent::Discard,
                )
                .await
        }
        EngineKindName::AutomationTimer => {
            registered
                .commit_subject_discard::<fleet_schedules::AutomationFinish, _>(
                    automation_finish_store(),
                    FinishEvent::Discard,
                )
                .await
        }
        EngineKindName::NoticeWindow => {
            registered
                .commit_subject_discard::<fleet_notices::NoticeWindowFinish, _>(
                    fleet_notices::notice_window_finish_store(),
                    fleet_notices::WindowFinishEvent::Discard,
                )
                .await
        }
        EngineKindName::S4aWake
        | EngineKindName::S4aWakeDelivery
        | EngineKindName::DirectMessage
        | EngineKindName::SystemMessageExpiry
        | EngineKindName::WorkspaceDrain
        | EngineKindName::S4bSchedule
        | EngineKindName::S4bScheduleRun
        | EngineKindName::EngineSource => {
            Ok(DiscardOutcome::Refused(AttemptRefusal::DiscardUnsupported))
        }
    }
}
