use super::*;
use crate::broker_wire::read_secret_frame;
use router_clock::ClockNow as _;
use router_clock::ManualClock;
use std::time::Duration;
fn id(n: u128) -> Uuid {
    Uuid::from_u128(0x019a3dce200070008000000000000000 + n)
}
struct Provider(Result<(), Reason>);
impl PersonMintPort for Provider {
    fn mint_fresh<'a>(&'a self, machine: &'a MachineId, _: ClockInstant) -> MintFuture<'a> {
        Box::pin(async move {
            self.0?;
            Ok(GatewayUpgrade {
                person_id: id(1),
                organization_id: id(2),
                target_machine_id: machine.as_str().parse().unwrap(),
                jti: id(3),
                url: format!("wss://central.example/v1/organizations/{}/ws/cli", id(2)),
                bearer: Zeroizing::new("abc.de_f.g-h".into()),
            })
        })
    }
}
async fn request(service: &PersonMintService, id: Uuid, clock: &ManualClock) -> Response {
    let mut bytes = Vec::new();
    service
        .deliver(
            &mut bytes,
            id,
            Previous::CentralUnavailable503 {},
            clock.monotonic_now().after(Duration::from_secs(2)),
        )
        .await
        .unwrap();
    read_secret_frame(&mut bytes.as_slice()).await.unwrap()
}
#[tokio::test]
async fn mint_refuses_a_valid_grant_for_a_different_person() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    // The provider returns person 1 in organization 2 for the requested machine.
    let service = PersonMintService::new(
        Some(Arc::new(Provider(Ok(())))),
        id(2),
        id(9),
        clock.clone(),
    );
    assert!(matches!(
        request(&service, id(88), &clock).await,
        Response::Refused {
            reason: Reason::TargetMismatch,
            ..
        }
    ));
}

#[tokio::test]
async fn fresh_remote_mint_after_503_is_single_use_and_charged_even_when_duplicate() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let service = PersonMintService::new(
        Some(Arc::new(Provider(Ok(())))),
        id(2),
        id(1),
        clock.clone(),
    );
    assert!(matches!(
        request(&service, Uuid::nil(), &clock).await,
        Response::Refused {
            reason: Reason::TargetMismatch,
            ..
        }
    ));
    assert!(
        matches!(request(&service,id(88),&clock).await,Response::Minted{target_machine_id,..} if target_machine_id==id(88))
    );
    for _ in 1..3 {
        assert!(matches!(
            request(&service, id(88), &clock).await,
            Response::Refused {
                reason: Reason::AlreadySpent,
                ..
            }
        ));
    }
    assert!(matches!(
        request(&service, id(88), &clock).await,
        Response::Refused {
            reason: Reason::RateLimited,
            retry_after_ms: Some(5000),
            ..
        }
    ));
    clock.advance(Duration::from_millis(5000)).unwrap();
    assert!(matches!(
        request(&service, id(88), &clock).await,
        Response::Refused {
            reason: Reason::AlreadySpent,
            ..
        }
    ));
}
#[tokio::test]
async fn a_failed_first_write_spends_the_jti_and_upstream_refusals_stay_distinct() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let service = PersonMintService::new(
        Some(Arc::new(Provider(Ok(())))),
        id(2),
        id(1),
        clock.clone(),
    );
    let (mut tx, rx) = tokio::io::duplex(4);
    drop(rx);
    assert!(
        service
            .deliver(
                &mut tx,
                id(4),
                Previous::Initial {},
                clock.monotonic_now().after(Duration::from_secs(2))
            )
            .await
            .is_err()
    );
    assert!(matches!(
        request(&service, id(4), &clock).await,
        Response::Refused {
            reason: Reason::AlreadySpent,
            ..
        }
    ));
    for (provider, expected) in [
        (None, Reason::ProviderUnavailable),
        (
            Some(Arc::new(Provider(Err(Reason::ProviderUnavailable))) as Arc<dyn PersonMintPort>),
            Reason::ProviderUnavailable,
        ),
        (
            Some(Arc::new(Provider(Err(Reason::LoginRequired)))),
            Reason::LoginRequired,
        ),
    ] {
        let service = PersonMintService::new(provider, id(2), id(1), clock.clone());
        assert!(
            matches!(request(&service,id(4),&clock).await,Response::Refused{reason,..} if reason==expected)
        );
    }
}

/// Wrong behavior rejected: a gateway stops and asks the owner to log in for a failure that
/// passes by itself, or keeps retrying one that only a new login ends.
#[test]
fn only_an_unusable_login_and_an_ended_session_ask_for_a_new_login() {
    use FleetCredentialError as Credential;
    use axum::http::StatusCode;
    use central_person_link_client::{OAuthTokenError, RefreshUncertainty};
    let mint = |status, error| PersonLinkError::MintRefused { status, error };
    let refresh = |status, oauth_error| {
        PersonLinkError::Credential(Credential::Exchange(TokenExchangeError::Refused {
            status,
            oauth_error,
        }))
    };
    let exchange = |error| PersonLinkError::Credential(Credential::Exchange(error));
    let limited = StatusCode::TOO_MANY_REQUESTS;
    let refused = StatusCode::UNAUTHORIZED;
    let cases = [
        (
            Reason::LoginRequired,
            vec![
                Credential::Missing.into(),
                Credential::GrantRefused.into(),
                Credential::SignInAgain(RefreshUncertainty::NoSavedSuccessor).into(),
                Credential::InvalidStoredCredential.into(),
                mint(refused, Some(MintErrorCode::SessionRequired)),
            ],
        ),
        (
            Reason::RateLimited,
            vec![mint(limited, None), refresh(limited, None)],
        ),
        (
            Reason::ProviderUnavailable,
            vec![
                mint(refused, Some(MintErrorCode::ProofRefused)),
                mint(refused, Some(MintErrorCode::OrganizationRefused)),
                mint(refused, Some(MintErrorCode::Other)),
                mint(refused, None),
                mint(StatusCode::FORBIDDEN, Some(MintErrorCode::SessionRequired)),
                mint(StatusCode::BAD_GATEWAY, None),
                refresh(refused, None),
                refresh(StatusCode::SERVICE_UNAVAILABLE, None),
                refresh(
                    StatusCode::BAD_REQUEST,
                    Some(OAuthTokenError::InvalidDpopProof),
                ),
                exchange(TokenExchangeError::Unreached),
                exchange(TokenExchangeError::Transport),
                exchange(TokenExchangeError::InvalidResponse),
                exchange(TokenExchangeError::Binding),
                Credential::Read.into(),
                Credential::Save.into(),
                Credential::Changed.into(),
                Credential::RefreshLock.into(),
                Credential::Proof.into(),
                PersonLinkError::Deadline,
                PersonLinkError::MintTransport,
                PersonLinkError::InvalidMintResponse,
                PersonLinkError::ConnectionState,
            ],
        ),
    ];
    for (reason, errors) in cases {
        for error in errors {
            assert_eq!(refusal_reason(&error), reason, "{error:?}");
        }
    }
}

fn limited(result: Result<(), Response>, expected_ms: u64) {
    assert!(matches!(result, Err(Response::Refused {
        reason: Reason::RateLimited, retry_after_ms: Some(ms), ..
    }) if ms == expected_ms));
}

#[test]
fn rejected_mints_neither_spend_the_other_bucket_nor_allocate_targets() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let service = PersonMintService::new(None, id(2), id(1), clock.clone());
    for _ in 0..3 {
        assert!(service.charge(id(10)).is_ok());
    }
    limited(service.charge(id(10)), 5000);
    for _ in 0..3 {
        assert!(service.charge(id(11)).is_ok());
    }
    limited(service.charge(id(12)), 2000);
    assert_eq!(service.state.lock().unwrap().per_target.len(), 2);
    clock.advance(Duration::from_millis(1999)).unwrap();
    limited(service.charge(id(12)), 1);
    clock.advance(Duration::from_millis(1)).unwrap();
    assert!(service.charge(id(12)).is_ok());
    for _ in 0..4 {
        limited(service.charge(id(12)), 2000);
    }
    clock.advance(Duration::from_secs(2)).unwrap();
    assert!(service.charge(id(12)).is_ok());
    clock.advance(Duration::from_secs(1)).unwrap();
    limited(service.charge(id(10)), 1000);
}

#[test]
fn only_admissions_evict_the_least_recently_charged_of_64_targets() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let service = PersonMintService::new(None, id(2), id(1), clock.clone());
    for n in 0..100 {
        if n >= 6 {
            let before = service
                .state
                .lock()
                .unwrap()
                .per_target
                .keys()
                .copied()
                .collect::<Vec<_>>();
            limited(service.charge(id(n)), 2000);
            assert_eq!(
                service
                    .state
                    .lock()
                    .unwrap()
                    .per_target
                    .keys()
                    .copied()
                    .collect::<Vec<_>>(),
                before
            );
            clock.advance(Duration::from_secs(2)).unwrap();
        }
        assert!(service.charge(id(n)).is_ok());
        let state = service.state.lock().unwrap();
        assert!(state.per_target.len() <= 64);
        assert!(state.per_target.contains_key(&id(n)));
    }
    let state = service.state.lock().unwrap();
    assert_eq!(
        state.per_target.keys().copied().collect::<Vec<_>>(),
        (36..100).map(id).collect::<Vec<_>>()
    );
}

#[tokio::test]
async fn upstream_rate_limit_cools_down_all_targets_for_ten_seconds() {
    let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
    let refusal = mint_refusal(PersonLinkError::MintRefused {
        status: axum::http::StatusCode::TOO_MANY_REQUESTS,
        error: None,
    });
    assert_eq!(refusal, Reason::RateLimited);
    let service = PersonMintService::new(
        Some(Arc::new(Provider(Err(refusal)))),
        id(2),
        id(1),
        clock.clone(),
    );
    assert!(matches!(
        request(&service, id(88), &clock).await,
        Response::Refused {
            reason: Reason::RateLimited,
            retry_after_ms: Some(10_000),
            ..
        }
    ));
    clock.advance(Duration::from_millis(9999)).unwrap();
    assert!(matches!(
        request(&service, id(89), &clock).await,
        Response::Refused {
            reason: Reason::RateLimited,
            retry_after_ms: Some(1),
            ..
        }
    ));
    assert!(
        !service
            .state
            .lock()
            .unwrap()
            .per_target
            .contains_key(&id(89))
    );
    clock.advance(Duration::from_millis(1)).unwrap();
    assert!(service.charge(id(89)).is_ok());
}

/// Wrong behavior rejected: a local peer is told another enrollment's Central, or none for
/// this enrollment's own target.
#[test]
fn the_person_link_url_is_known_only_from_this_enrollments_target() {
    const ISSUER: &str = "https://signin.example.invalid";
    let target = |organization: Uuid, issuer: &str, origin: &str| {
        serde_json::json!({
            "issuer": issuer,
            "organizationId": organization,
            "centralAdminAudience": "https://central.example.invalid/admin",
            "centralPublicOrigin": origin,
            "ownerFleetCliClientId": "fixture-client",
        })
        .to_string()
    };
    let origin = "https://central.example.invalid:8443";
    let ours = target(id(2), ISSUER, origin);
    let url = format!(
        "wss://central.example.invalid:8443/v1/organizations/{}/ws/cli",
        id(2)
    );
    for (case, saved, expected) in [
        ("no target", vec![], None),
        (
            "own target",
            vec![("central-target.json", ours.clone())],
            Some(url.as_str()),
        ),
        (
            "fallback target",
            vec![("prod-central-target.json", ours)],
            Some(url.as_str()),
        ),
        (
            "another organization's target",
            vec![("central-target.json", target(id(7), ISSUER, origin))],
            None,
        ),
        (
            "another deployment's target",
            vec![(
                "central-target.json",
                target(id(2), "https://other.example.invalid", origin),
            )],
            None,
        ),
        (
            "a plaintext Central",
            vec![(
                "central-target.json",
                target(id(2), ISSUER, "http://127.0.0.1:8787"),
            )],
            None,
        ),
        (
            "not a target",
            vec![("central-target.json", "{}".to_owned())],
            None,
        ),
    ] {
        let root = tempfile::tempdir().unwrap();
        for (name, document) in saved {
            std::fs::write(root.path().join(name), document).unwrap();
        }
        let service = PersonMintService::for_enrollment(
            root.path(),
            id(2),
            id(1),
            ISSUER.into(),
            Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH)),
        );
        assert_eq!(service.person_link_url(), expected, "{case}");
    }
}

#[cfg(all(target_os = "macos", debug_assertions))]
mod debug_enrollment {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{PermissionsExt, symlink},
        path::Path,
    };

    const ISSUER: &str = "https://signin.example.invalid";
    const CREDENTIAL: &str = "debug-fleet-credential.json";

    fn enrolled_root() -> io::Result<tempfile::TempDir> {
        switchboard_outbound_tls::install_post_quantum_tls_provider().map_err(io::Error::other)?;
        let root = tempfile::tempdir()?;
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o700))?;
        let target = serde_json::json!({
            "issuer": ISSUER,
            "organizationId": id(2),
            "centralAdminAudience": "https://central.example.invalid/admin",
            "centralPublicOrigin": "https://central.example.invalid",
            "ownerFleetCliClientId": "fixture-client",
        });
        fs::write(root.path().join("central-target.json"), target.to_string())?;
        let marker = serde_json::json!({"state": "loginRequired", "refresh_attempt": id(4)});
        let path = root.path().join(CREDENTIAL);
        fs::write(&path, marker.to_string())?;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        Ok(root)
    }

    fn enroll(root: &Path, clock: &Arc<ManualClock>) -> PersonMintService {
        PersonMintService::for_enrollment(root, id(2), id(1), ISSUER.into(), clock.clone())
    }

    #[tokio::test]
    async fn insecure_file_disables_mint_instead_of_using_keychain() -> io::Result<()> {
        let root = enrolled_root()?;
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let path = root.path().join(CREDENTIAL);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644))?;
        let service = enroll(root.path(), &clock);
        if service.provider.is_some() {
            return Err(io::Error::other("0644 credential enabled a mint provider"));
        }
        if !matches!(
            request(&service, id(88), &clock).await,
            Response::Refused {
                reason: Reason::ProviderUnavailable,
                ..
            }
        ) {
            return Err(io::Error::other(
                "a rejected credential file was not reported as an outage",
            ));
        }

        let original = root.path().join("original");
        fs::rename(&path, &original)?;
        fs::set_permissions(&original, fs::Permissions::from_mode(0o600))?;
        symlink(original, path)?;
        if enroll(root.path(), &clock).provider.is_some() {
            return Err(io::Error::other("symlink enabled a mint provider"));
        }
        Ok(())
    }

    #[tokio::test]
    async fn mint_reads_the_isolated_login_marker_and_locks_in_its_root() -> io::Result<()> {
        let root = enrolled_root()?;
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        let lock = root.path().join("debug-central-login.lock");
        let service = enroll(root.path(), &clock);
        if service.provider.is_none() || lock.try_exists()? {
            return Err(io::Error::other(
                "expected an idle provider before first mint",
            ));
        }
        if !matches!(
            request(&service, id(88), &clock).await,
            Response::Refused {
                reason: Reason::LoginRequired,
                ..
            }
        ) || !lock.is_file()
        {
            return Err(io::Error::other(
                "mint did not lock and reject the isolated login marker",
            ));
        }
        Ok(())
    }

    #[test]
    fn only_absence_in_a_private_root_keeps_the_keychain_provider() -> io::Result<()> {
        let root = enrolled_root()?;
        let clock = Arc::new(ManualClock::new(chrono::DateTime::UNIX_EPOCH));
        fs::remove_file(root.path().join(CREDENTIAL))?;
        // Constructing the provider does not load its Keychain item.
        if enroll(root.path(), &clock).provider.is_none() {
            return Err(io::Error::other("missing file disabled normal enrollment"));
        }
        let forbidden = root.path().join(".CODEX-ROUTER");
        fs::create_dir(&forbidden)?;
        fs::set_permissions(&forbidden, fs::Permissions::from_mode(0o700))?;
        fs::copy(
            root.path().join("central-target.json"),
            forbidden.join("central-target.json"),
        )?;
        fs::write(forbidden.join(CREDENTIAL), b"{}")?;
        fs::set_permissions(
            forbidden.join(CREDENTIAL),
            fs::Permissions::from_mode(0o600),
        )?;
        if enroll(&forbidden, &clock).provider.is_some() {
            return Err(io::Error::other("forbidden root enabled a provider"));
        }
        Ok(())
    }
}
