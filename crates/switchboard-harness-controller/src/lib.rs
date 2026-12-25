//! Controller task, admission and session ownership shared by harnesses.
#![forbid(unsafe_code)]

// Keep a single implementation when a Host fixture needs an internal method or type.
// The production expansion is always crate-private, even on debug builds.
macro_rules! test_visible {
    ($(#[$attr:meta])* pub(crate) $($item:tt)*) => {
        #[cfg(not(any(test, feature = "test-support")))]
        $(#[$attr])*
        pub(crate) $($item)*
        #[cfg(any(test, feature = "test-support"))]
        $(#[$attr])*
        pub $($item)*
    };
}

mod cache_warm_setting;
pub mod external_provider_approval_context;
pub(crate) mod provider_model_catalog;
mod session_access_log;
pub mod session_authority;
pub mod session_mcp_token_port;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_task;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod session_owner_task;

pub use cache_warm_setting::CacheWarmSetting;
pub use external_provider_approval_context::ExternalProviderApprovalContext;
pub use session_owner_task::OwnerMailboxUnavailable;
pub use session_store_lane::STORE_WAIT;

#[cfg(any(test, feature = "test-support"))]
pub mod binding_dispatch_permit;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod binding_dispatch_permit;
#[cfg(any(test, feature = "test-support"))]
pub mod binding_store_fixture;
pub mod host_request_policy;
#[cfg(any(test, feature = "test-support"))]
pub mod operation_machines;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod operation_machines;
#[cfg(any(test, feature = "test-support"))]
pub mod provider_operation_custody;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod provider_operation_custody;
pub mod provider_operation_settlement;
pub mod provider_queue_operation_registry;
pub mod provider_session_setup;
#[cfg(any(test, feature = "test-support"))]
pub mod session_close_evidence;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod session_close_evidence;
pub mod session_owner_calls;
pub(crate) mod session_owner_delivery_evidence;
pub mod session_owner_door;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_execution;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod session_owner_execution;
pub mod session_owner_ingress;
pub mod session_owner_lifecycle_reports;
pub mod session_owner_notice;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_preparation_fixture;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_publication;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod session_owner_publication;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_registry;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod session_owner_registry;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_storage;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod session_owner_storage;
#[cfg(test)]
mod session_owner_task_wire_settlement_test;
#[cfg(any(test, feature = "test-support"))]
pub mod session_store_lane;
#[cfg(not(any(test, feature = "test-support")))]
pub(crate) mod session_store_lane;

#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_scripted_harness_test_support;

pub mod external_provider_supervisor;
