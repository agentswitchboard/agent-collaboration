//! Test-only recorders and native permission answers for ACP integration fixtures.
pub mod conversation_operation_recorder;
#[cfg(test)]
pub mod native_approval_peer;
#[cfg(all(not(test), feature = "test-support"))]
pub mod native_approval_peer;
pub mod native_permission_echo;
pub mod recording_scratch_scopes;

#[cfg(feature = "test-support")]
pub mod binding_preservation;

#[cfg(feature = "test-support")]
pub async fn load_managed_session(
    catalog: &mut crate::AcpSchemaCatalog,
    inputs: crate::SessionSetupInputs,
    servers: &crate::RouterThreadServers,
) -> Result<crate::AcpSessionBinding, crate::SessionSetupError> {
    crate::AcpSessionBinding::load_existing_guarded(catalog, inputs, None, Some(servers), None)
        .await
        .map(|(binding, _)| binding)
}
