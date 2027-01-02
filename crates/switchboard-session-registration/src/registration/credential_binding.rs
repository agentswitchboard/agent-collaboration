use super::{
    CentralSessionId, ProviderRegistrationAttachment, ProviderSessionBinding, RegistrationFailure,
    SessionRef, SessionSecretContext,
};
pub(super) fn credential_matches_binding(
    credential: &switchboard_credentials_store::StoredSessionCredential,
    target: &SessionRef,
    attachment: &ProviderRegistrationAttachment,
    binding: &ProviderSessionBinding,
) -> bool {
    credential.central_session_id == binding.central_session_id
        && attachment_matches_credential(credential, target, attachment)
}

pub(super) fn attachment_matches_credential(
    credential: &switchboard_credentials_store::StoredSessionCredential,
    target: &SessionRef,
    attachment: &ProviderRegistrationAttachment,
) -> bool {
    credential.attachment_generation >= 1
        && credential.endpoint_service_id == String::from(target.endpoint.service_id.clone())
        && credential.endpoint_id == String::from(target.endpoint.endpoint_id.clone())
        && credential.machine_id == attachment.machine_id
        && credential.organization_id == attachment.organization_id.as_str()
        && credential.enrollment_id == attachment.enrollment_id.as_str()
        && credential.workspace_id == attachment.workspace_id
        && credential.agent_session_id.as_str() == String::from(target.session_id.clone())
}

pub(super) fn secret_context(
    target: &SessionRef,
    attachment: &ProviderRegistrationAttachment,
    central_id: &CentralSessionId,
) -> Result<SessionSecretContext, RegistrationFailure> {
    SessionSecretContext::new(
        attachment.machine_id.as_str(),
        attachment.enrollment_id.as_str(),
        &String::from(target.session_id.clone()),
        central_id.as_str(),
    )
    .map_err(|_| RegistrationFailure::Store)
}
