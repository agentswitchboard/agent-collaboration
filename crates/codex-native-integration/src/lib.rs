//! Version-bounded integration with the managed upstream Codex executable.

mod app_server_launch;
mod codex_project_trust;
pub use codex_project_trust::{
    CodexHomeProjectTrust, CodexProjectTrustLookup, ProjectTrustAnswer, ProjectTrustMatchKind,
};
mod stored_thread_catalog;
mod stored_thread_query;
pub use stored_thread_catalog::{StoredThreadCatalog, StoredThreadResumeRecord};
pub use stored_thread_query::path_sql_values;
pub use stored_thread_query::{
    StoredThreadCursor, StoredThreadProvider, StoredThreadQuery, StoredThreadRoot,
    StoredThreadSort, StoredThreadSource, stored_thread_page_query,
};
mod desktop_launch_policy;
mod native_executable_identity;
mod native_protocol_observation;
mod native_session_launch;
mod native_state_paths;
mod remote_control_observation;
mod remote_resume_permission_keys;
mod rex_env;
mod router_approvals_reviewer;
mod router_profile_projection;
mod router_tool_locations;
mod stored_repository_identity;

pub use app_server_launch::AppServerCommandSpec;
pub use desktop_launch_policy::DesktopLaunchPolicyCommand;
pub use desktop_launch_policy::DesktopLaunchPolicyError;
pub use native_executable_identity::ExecutableIdentity;
pub use native_executable_identity::ExecutableIdentityError;
pub use native_executable_identity::ExecutableIdentityTask;
pub use native_executable_identity::UpdaterCommandSpec;
pub use native_executable_identity::executable_identity;
pub use native_executable_identity::executable_identity_sync;
pub use native_executable_identity::executable_version;
pub use native_executable_identity::executable_version_sync;
pub use native_executable_identity::managed_executable_version;
pub use native_executable_identity::parse_executable_version;
pub use native_executable_identity::start_executable_identity;
pub use native_executable_identity::{RecordedExecutableIdentity, RecordedExecutableIdentityError};
pub use native_protocol_observation::AppServerObservation;
pub use native_protocol_observation::CodexProtocolError;
pub use native_protocol_observation::observe_app_server;
pub use native_protocol_observation::observe_app_server_on_clock;
pub use native_session_launch::CallerOverrides;
pub use native_session_launch::NativeWorkingDirectoryMetadata;
pub use native_session_launch::ResumeModelChoice;
pub use native_session_launch::SessionLaunch;
pub use native_session_launch::SessionProfile;
pub use native_session_launch::caller_overrides;
pub use native_session_launch::native_working_directory_metadata;
pub use native_state_paths::CodexPaths;
pub use remote_control_observation::RemoteControlObservation;
pub use remote_resume_permission_keys::{
    REMOTE_RESUME_PERMISSION_KEYS, profile_remote_resume_permission_keys,
};
pub use rex_env::{is_rex_env_key, strip_rex_env_std, strip_rex_env_tokio};
pub use router_approvals_reviewer::{
    ROUTER_APPROVALS_REVIEWER, is_auto_approvals_reviewer, set_router_approvals_reviewer,
};
pub use router_profile_projection::CodexRouterProfile;
pub use router_profile_projection::DEFAULT_ROUTER_PORT;
pub use router_profile_projection::router_permission_profile_overrides;
pub use router_tool_locations::{
    READ_ONLY_INSIDE_TOOL_LOCATIONS, RESTRICTED_TOOL_LOCATIONS, SYSTEM_TMP_ROOT,
    WORKSPACE_TOOL_LOCATIONS, current_effective_uid, prepare_router_tool_locations,
    restricted_uid_tool_locations, verified_pnpm_lock_directories,
};
pub use stored_repository_identity::{
    RepositoryIdentity, non_empty_trimmed, normalize_git_origin_url, normalize_path,
    normalized_paths_resolve_to_same_location, path_identity_candidates,
    paths_resolve_to_same_location, repository_contains_session,
};

mod session_search_expression;
pub use session_search_expression::SessionSearchDocument;
pub use session_search_expression::SessionSearchExpression;
mod native_protocol_connection;
pub use native_protocol_connection::{NativeConnectionError, NativeProtocolConnection};

mod native_input_submission;
mod native_payload_schemas;
mod native_schema_bundle;
mod native_schema_digest;
mod native_schema_export;
mod native_schema_validation;
mod validated_native_request;
pub use native_payload_schemas::{NativeOperation, NativePayloadSchemas};
pub use native_schema_export::NativeSchemaExport;
pub use native_schema_validation::NativeSchemaValidator;
mod schema_bundle_storage;
mod schema_export_collection;
mod schema_json_validation;
pub use native_schema_bundle::{NativeSchemaBundle, NativeSchemaError};
pub use native_schema_digest::{NativeSchemaDigest, NativeSchemaDigestError};
pub use schema_bundle_storage::{SchemaBundleRetirement, retire_unused_schema_bundles};
mod router_scratch_scopes;
#[cfg(feature = "test-support")]
pub mod scratch_scope_test_support;
pub use router_scratch_scopes::{
    SCRATCH_DIRECTORY_NAME, SCRATCH_LAST_USED_FILE_NAME, SCRATCH_REMOVAL_PREFIX,
    SESSION_TEMP_DIRECTORY_NAME, ScratchScopeExclusiveLock, checked_temp_root,
    prepare_scratch_scope, prepare_scratch_scope_used_at, prepare_session_temp,
    remove_detached_temp, remove_scope_pair, rename_scope_pair, router_scratch_root,
    router_session_temp_root, scope_pair_last_change, scratch_scope_last_change,
    session_temp_dir_for_scratch, session_temp_dir_name, try_lock_scratch_scope_exclusively,
};
mod native_thread_operations;
mod required_tool_servers;
pub use native_input_submission::NativeInputSubmission;
pub use required_tool_servers::required_tool_server_failure;

mod debug_endpoint_selection;
pub use debug_endpoint_selection::{
    AppServerEndpointSelection, select_app_server_endpoint, validate_debug_directory,
    validate_debug_endpoint,
};

mod debug_profile_projection;
pub use debug_profile_projection::{
    DebugCodexProfile, DebugProfileError, project_debug_profile_endpoint,
};
