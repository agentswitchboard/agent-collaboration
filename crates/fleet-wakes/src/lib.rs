//! The wake job's owned rules, rows and plans, and Central's prompt-cache
//! keep-warm defaults and overrides.
#![forbid(unsafe_code)]

mod due_queries;
mod finish;
mod keep_warm;
mod keep_warm_model;
mod keep_warm_service;
mod keep_warm_store;
mod request_plan;
mod s4a_delivery_machine;
mod s4a_delivery_rearm;
mod s4a_delivery_store_rows;
mod s4a_due_entries;
mod s4a_handoff;
mod s4a_operation_receipt;
mod s4a_store_values;
#[cfg(test)]
mod s4a_test_fixtures;
mod s4a_wake_errors;
mod s4a_wake_machine;
mod s4a_wake_model;
mod s4a_wake_repository;
mod s4a_wake_rules;
mod s4a_wake_service;
mod s4a_wake_store_rows;
mod s4a_wake_views;
mod stored_rows;
mod timed_store;
mod timing;
mod wake_timer;

pub use due_queries::due_wakes;
pub use finish::{WakeFinish, wake_finish_store};
pub use keep_warm::{
    EffectiveKeepWarm, KEEP_WARM_EVERY_MINUTES, KEEP_WARM_FOR_HOURS, KeepWarmCadence,
    KeepWarmCadenceRefusal, KeepWarmConflict, KeepWarmIdRefusal, KeepWarmOverride,
    KeepWarmOverrideId, KeepWarmPolicy, KeepWarmScope, KeepWarmScopeKind, KeepWarmSessionToggle,
    KeepWarmSource, KeepWarmSubject, compiled_keep_warm_default, resolve_keep_warm,
};
pub use keep_warm_model::{KEEP_WARM_MODEL_KEY_MAX_CHARS, KeepWarmModelKey, KeepWarmModelRefusal};
pub use keep_warm_service::{
    KEEP_WARM_PAGE_MAX, KeepWarmChange, KeepWarmCleared, KeepWarmOverrideKey, KeepWarmOverridePage,
    KeepWarmPageSize, KeepWarmService, KeepWarmServiceError,
};
pub use request_plan::{cancel_wake_read, plan_cancel_wake, plan_set_wake};
pub use s4a_delivery_machine::{
    DeliveryEffect, DeliveryEvent, DeliveryState, RearmApproval, WakeDelivery, WakeDeliveryMachine,
};
pub use s4a_delivery_rearm::rearm_retired_delivery;
pub use s4a_due_entries::{s4a_delivery_due_key, s4a_wake_due_key};
pub use s4a_handoff::{
    HandoffOutcome, HandoffReceipt, HandoffRequest, PermanentFailure, TemporaryFailure, WakeOrigin,
};
pub use s4a_wake_machine::{
    DeliveryReport, NewWakeDelivery, WaitOutcome, WakeEffect, WakeEvent, WakeMachine, WakeReport,
};
pub use s4a_wake_model::{
    AdmittedWake, DeliveryView, OnExistingWake, SavedWakeMessage, TrackedWake,
    WakeAdmissionRequest, WakeCaller, WakeCreator, WakeDeliveryLink, WakeFirstFire, WakeRefusal,
    WakeRepetition,
};
pub use s4a_wake_rules::{
    GRID_SECONDS, ONE_SHOT_GRACE_SECONDS, ONE_SHOT_HORIZON_SECONDS, REPEATING_LIFETIME_SECONDS,
    WakeAdmission, WakeSlotHolder, admit_timing, admit_wake,
};
pub use s4a_wake_service::{
    DeliveryPorts, ExpireWakeOffer, FirstFireObservation, MachineConnected, PlanWakeOffer,
    S4aDueResult, S4aWakeService, WakeMailOutcome, WakeMailSettlement, WakeRecipientLookup,
    WakeRefusalKind,
};
pub use s4a_wake_views::proven_caller;
pub use stored_rows::WakeRow;
pub use timed_store::WakeStore;
pub use timing::FreshWakeCommand;
pub use wake_timer::{Effect, Event, State, WakeTimer};
