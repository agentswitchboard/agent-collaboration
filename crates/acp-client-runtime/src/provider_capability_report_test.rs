use super::*;
use agent_client_protocol::schema::ProtocolVersion;
use session_event_model::ProviderAuthStatus;

/// Oracle: specification E13/R23 keeps connection auth status separate
/// from Session state and reports silence as notReported.
#[test]
fn connection_auth_status_starts_unreported() {
    assert_eq!(
        ProviderCapabilityReport::default().auth_status,
        ProviderAuthStatus::NotReported
    );
}

/// The initialize wire fixture proves Router advertises form elicitation;
/// its Session report must expose that back-door ability to answer Questions.
#[test]
fn advertised_form_elicitation_is_reported_for_each_session() {
    let response = InitializeResponse::new(ProtocolVersion::V1);
    let report =
        ProviderCapabilityReport::from_initialize(&response, crate::SteerWire::RouterExtension);
    assert!(report.supports_elicitation);
    assert!(report.to_session_model().elicitation);
}

#[test]
fn fork_requires_an_advertisement_and_survives_the_owner_projection() {
    let mut hello = InitializeResponse::new(ProtocolVersion::V1);
    for advertised in [false, true] {
        hello.agent_capabilities.session_capabilities.fork = advertised.then(Default::default);
        let report =
            ProviderCapabilityReport::from_initialize(&hello, crate::SteerWire::RouterExtension);
        let model = report.to_session_model();
        assert_eq!(model.fork, advertised);
        assert_eq!(
            ProviderCapabilityReport::default()
                .with_session_model(&model)
                .supports_fork,
            advertised
        );
    }
}
