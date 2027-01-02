use super::*;
use crate::RefreshUncertainty;
use reqwest::StatusCode;

const OAUTH_CODES: [(&str, OAuthTokenError, &str); 7] = [
    (
        "invalid_grant",
        OAuthTokenError::InvalidGrant,
        "invalid_grant",
    ),
    (
        "invalid_client",
        OAuthTokenError::InvalidClient,
        "invalid_client",
    ),
    (
        "invalid_request",
        OAuthTokenError::InvalidRequest,
        "invalid_request",
    ),
    (
        "invalid_dpop_proof",
        OAuthTokenError::InvalidDpopProof,
        "invalid_dpop_proof",
    ),
    (
        "invalid_target",
        OAuthTokenError::InvalidTarget,
        "invalid_target",
    ),
    (
        "temporarily_unavailable",
        OAuthTokenError::TemporarilyUnavailable,
        "temporarily_unavailable",
    ),
    ("INVALID_GRANT", OAuthTokenError::Other, "other_oauth_error"),
];

fn every_error_status() -> impl Iterator<Item = StatusCode> {
    (300..=599).map(|status| StatusCode::from_u16(status).unwrap())
}

/// Walks every status from 300 to 599 with every code and with none.
#[test]
fn only_a_400_that_names_invalid_grant_ends_the_saved_login() {
    let mut definite = Vec::new();
    for status in every_error_status() {
        let codes = OAUTH_CODES.map(|(_, code, _)| Some(code));
        for oauth_error in codes.into_iter().chain([None]) {
            let refused = TokenExchangeError::Refused {
                status,
                oauth_error,
            };
            if refused.is_definite_grant_refusal() {
                definite.push((status.as_u16(), oauth_error));
            }
        }
    }
    assert_eq!(definite, [(400, Some(OAuthTokenError::InvalidGrant))]);
    for other in [
        TokenExchangeError::Unreached,
        TokenExchangeError::Transport,
        TokenExchangeError::InvalidResponse,
        TokenExchangeError::Binding,
    ] {
        assert!(!other.is_definite_grant_refusal());
    }
}

#[test]
fn a_token_refusal_logs_its_code_or_else_the_group_of_its_status() {
    for (sent, code, logged) in OAUTH_CODES {
        assert_eq!(OAuthTokenError::from_code(sent), code);
        let refused = TokenExchangeError::Refused {
            status: StatusCode::BAD_REQUEST,
            oauth_error: Some(code),
        };
        assert_eq!(refused.failure_kind(), logged);
        assert_eq!(refused.http_status(), Some(400));
    }
    for status in every_error_status() {
        let refused = TokenExchangeError::Refused {
            status,
            oauth_error: None,
        };
        let expected = match status.as_u16() {
            401 => "http_401",
            429 => "http_429",
            500.. => "http_5xx",
            _ => "unexpected_status",
        };
        assert_eq!(refused.failure_kind(), expected, "{status}");
    }
}

#[test]
fn a_mint_refusal_logs_why_only_when_a_401_says_so() {
    for (sent, code, logged) in [
        (
            "session-required",
            MintErrorCode::SessionRequired,
            "mint_401_session_required",
        ),
        (
            "proof-refused",
            MintErrorCode::ProofRefused,
            "mint_401_proof_refused",
        ),
        (
            "organization-refused",
            MintErrorCode::OrganizationRefused,
            "mint_401_other",
        ),
        ("session_required", MintErrorCode::Other, "mint_401_other"),
    ] {
        assert_eq!(MintErrorCode::from_code(sent), code);
        let refused = PersonLinkError::MintRefused {
            status: StatusCode::UNAUTHORIZED,
            error: Some(code),
        };
        assert_eq!(refused.failure_kind(), logged);
    }
    for status in every_error_status() {
        let refused = PersonLinkError::MintRefused {
            status,
            error: None,
        };
        let expected = match status.as_u16() {
            401 => "mint_401_other",
            403 => "mint_403",
            429 => "mint_429",
            500.. => "mint_5xx",
            _ => "mint_unexpected_status",
        };
        assert_eq!(refused.failure_kind(), expected, "{status}");
        assert_eq!(refused.http_status(), Some(status.as_u16()));
    }
}

#[test]
fn a_mint_that_failed_in_its_refresh_logs_the_refresh_failure() {
    for (error, logged, http_status) in [
        (FleetCredentialError::Missing, "missing_credential", None),
        (FleetCredentialError::Read, "keychain_read_error", None),
        (
            FleetCredentialError::InvalidStoredCredential,
            "invalid_stored_credential",
            None,
        ),
        (FleetCredentialError::RefreshLock, "lock_io_error", None),
        (FleetCredentialError::Save, "keychain_save_failed", None),
        (FleetCredentialError::Changed, "keychain_changed", None),
        (
            FleetCredentialError::SignInAgain(RefreshUncertainty::NoSavedSuccessor),
            "already_login_required",
            None,
        ),
        (
            FleetCredentialError::GrantRefused,
            "invalid_grant",
            Some(400),
        ),
        (FleetCredentialError::Proof, "proof_sign_error", None),
        (
            FleetCredentialError::Exchange(TokenExchangeError::Unreached),
            "unreached",
            None,
        ),
        (
            FleetCredentialError::Exchange(TokenExchangeError::Refused {
                status: StatusCode::BAD_GATEWAY,
                oauth_error: None,
            }),
            "http_5xx",
            Some(502),
        ),
    ] {
        let error = PersonLinkError::Credential(error);
        assert_eq!(error.failure_kind(), logged);
        assert_eq!(error.http_status(), http_status);
    }
}
