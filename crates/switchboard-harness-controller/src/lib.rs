//! Controller task, admission and session ownership shared by harnesses.
#![forbid(unsafe_code)]

mod cache_warm_setting;
pub mod external_provider_approval_context;
pub mod provider_model_catalog;
pub mod session_authority;
pub mod session_mcp_token_port;
pub mod session_owner_task;

pub use cache_warm_setting::CacheWarmSetting;
pub use external_provider_approval_context::ExternalProviderApprovalContext;

pub mod binding_dispatch_permit;
#[cfg(any(test, feature = "test-support"))]
pub mod binding_store_fixture;
pub mod host_request_policy;
pub mod operation_machines;
pub mod provider_operation_custody;
pub mod provider_operation_settlement;
pub mod provider_queue_operation_registry;
pub mod provider_session_setup;
pub mod session_close_evidence;
pub mod session_owner_calls;
pub mod session_owner_delivery_evidence;
pub mod session_owner_door;
pub mod session_owner_execution;
pub mod session_owner_ingress;
pub mod session_owner_lifecycle_reports;
pub mod session_owner_notice;
#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_preparation_fixture;
pub mod session_owner_publication;
pub mod session_owner_registry;
pub mod session_owner_storage;
#[cfg(test)]
mod session_owner_task_wire_settlement_test;
pub mod session_store_lane;

#[cfg(any(test, feature = "test-support"))]
pub mod session_owner_scripted_harness_test_support;

pub mod external_provider_supervisor;
