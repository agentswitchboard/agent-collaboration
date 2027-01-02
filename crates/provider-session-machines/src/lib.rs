//! The pure state machines of provider sessions and their operations (D1
//! state machines, owner Decision 5): each is a reducer over state-machine-
//! core, with no I/O, no locks and no clock reads. The connection, the Host
//! and their cells hold the state and run the effects.

pub mod approval_notice_history;
pub mod approval_notice_queue;
pub mod approval_notice_wake;
pub mod cache_warm_policy;
pub mod harness_lifecycle;
pub mod monotonic_instant;
pub mod native_scheduled_prompt;
pub mod operation_scope;
pub mod prompt_before_load_machine;
mod provider_model_reasoning;
mod provider_setting_choice;
pub mod provider_setting_kind;
pub mod provider_settings_catalog;
pub mod queue_line_machine;
pub mod queued_entry_machine;
pub mod scheduled_prompt;
mod session_cell_machine;
pub mod session_generation;
pub mod session_lifecycle_answers;
pub mod session_lifecycle_machine;
pub mod session_owner;
pub mod session_refusal_answers;
pub mod session_setting_machine;
pub mod session_turn_machine;
pub mod session_warm_machine;
pub mod tool_ownership;
pub mod unanswered_ask_queue;
pub mod uncertainty_cell_machine;
mod warm_run;

pub use warm_run::WarmRun;

pub use monotonic_instant::MonotonicInstant;
pub use provider_model_reasoning::{
    ModelReasoning, ModelReasoningEntry, ModelReasoningMetadata, ModelReasoningSelect,
    ModelReasoningUnknown,
};
pub use provider_setting_choice::ProviderSettingChoice;
pub use provider_setting_kind::ProviderSettingKind;
pub use provider_settings_catalog::{
    EffectiveProviderSettings, FastObserved, ProviderConfigOption, ProviderConfigValue,
    ProviderModeObservation, ProviderSettingsCatalog, ProviderSettingsCatalogRecord,
};
pub use session_generation::SessionGeneration;
// The Host names these harness contracts through this crate.
pub use switchboard_harness_contracts::{
    AutoRealization, ExternalProviderCreatedSession, InvalidSettingSessionDisposition,
    ProviderSessionActivity,
};
