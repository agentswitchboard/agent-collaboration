use super::{FleetCredentialError, FleetLoginError as Login, FleetTargetError, TokenExchangeError};
use reqwest::StatusCode;

#[test]
fn login_endings_give_the_reason_and_next_command() {
    assert_eq!(
        Login::StartUnavailable(StatusCode::SERVICE_UNAVAILABLE).to_string(),
        "Sign-in is busy or not available at the moment (HTTP 503 Service Unavailable). Wait a minute and run codex-router central login again."
    );
    assert_eq!(
        Login::ProofRefused.to_string(),
        "Sign-in did not accept this Mac's proof (invalid_dpop_proof). The usual reason is a wrong clock. Turn on \"Set time and date automatically\" in System Settings, then run codex-router central login again."
    );
    for (minutes, unit) in [(1, "minute"), (10, "minutes")] {
        assert_eq!(
            Login::UnreachableUntilExpiry { minutes }.to_string(),
            format!(
                "Sign-in did not answer until the code ended after {minutes} {unit}. If you approved it, nothing was saved here. Check your connection and run codex-router central login again."
            )
        );
    }
    for (ending, reason) in [
        (Login::Target(FleetTargetError::Read), "target file"),
        (Login::StartTransport, "reach Sign-in"),
        (Login::StartRefused(StatusCode::FORBIDDEN), "403"),
        (Login::InvalidDeviceResponse, "invalid device instructions"),
        (Login::ShowInstructions, "display"),
        (Login::Denied, "You denied"),
        (
            Login::Expired { minutes: 10 },
            "10 minutes without approval",
        ),
        (Login::Refused("invalid_grant"), "invalid_grant"),
        (
            Login::AnswerLost("invalid_grant"),
            "answer to an approved sign-in may have been lost",
        ),
        (Login::Deadline, "30 seconds"),
        (
            Login::Credential(FleetCredentialError::Save),
            "save the Central login to the Keychain",
        ),
        (
            Login::Credential(FleetCredentialError::Changed),
            "Another command changed",
        ),
        (
            Login::Credential(FleetCredentialError::Exchange(TokenExchangeError::Binding)),
            "organization",
        ),
        (
            Login::Credential(FleetCredentialError::Exchange(
                TokenExchangeError::InvalidResponse,
            )),
            "invalid Fleet token response",
        ),
    ] {
        let message = ending.to_string();
        assert!(message.contains(reason), "{message}");
        assert!(message.contains("codex-router central login"), "{message}");
    }
}
