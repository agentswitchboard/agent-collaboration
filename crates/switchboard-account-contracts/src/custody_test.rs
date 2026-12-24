use super::*;

struct UnusedRenewal;
impl LeaseRenewalHook for UnusedRenewal {
    fn renew(&self, _: LeaseId) -> CommercialLeaseOutcome {
        panic!("validation must not renew")
    }
}
#[test]
fn only_https_gateways_without_credentials_or_parameters_are_accepted() {
    let validate = |url: &str, token: &str| {
        validate_commercial_lease_delivery(&CommercialCredentialDelivery::GatewayBearerLease {
            endpoint_url: url.into(),
            bearer_token: Zeroizing::new(token.into()),
            renewal_hook: Box::new(UnusedRenewal),
        })
    };
    let valid = "https://gateway.example:443/v1";
    assert_eq!(validate(valid, "token"), Ok(()));
    for url in [
        "http://gateway.example",
        "https://",
        "https:///missing",
        "https://@h",
        "https://user:secret@h",
        "https://h?",
        "https://h#",
        "https://h/path?q",
        "https://h:bad",
        "https://h\\other",
        "https://h\nother",
    ] {
        assert_eq!(
            validate(url, "token"),
            Err(InvalidCommercialDelivery),
            "{url:?}"
        );
    }
    for token in ["", " \t", "x\r\ny"] {
        assert_eq!(validate(valid, token), Err(InvalidCommercialDelivery));
    }
}

#[test]
fn both_environment_deliveries_reject_protected_names_even_beside_a_valid_entry() {
    for name in [
        "Home",
        "pAtH",
        "TMPDIR",
        "DYLD_INSERT_LIBRARIES",
        "LD_PRELOAD",
        "NODE_OPTIONS",
        "BASH_ENV",
        "ENV",
        "ZDOTDIR",
        "PythonPath",
        "CLAUDE_CONFIG_DIR",
        "CLAUDE_CODE_EXECUTABLE",
        "CODEX_HOME",
        "AGY_CLI_FORCE_FILE_TOKEN_STORAGE",
        "cursor_config",
        "GROK_HOME",
        "SSL_CERT_FILE",
        "http_proxy",
        "HTTPS_PROXY",
        "all_proxy",
        "No_Proxy",
        "bad=name",
        "aws_access_key_id",
        "AWS_SESSION_TOKEN",
    ] {
        let vars = Zeroizing::new(vec![
            ("AWS_ACCESS_KEY_ID".into(), "fixture".into()),
            (name.to_owned(), "fixture".into()),
        ]);
        let expected = if name == "AWS_SESSION_TOKEN" {
            Ok(())
        } else {
            Err(InvalidCommercialDelivery)
        };
        for delivery in [
            CommercialCredentialDelivery::ShortLivedCloudStsLease {
                env_vars: vars.clone(),
                renewal_hook: Box::new(UnusedRenewal),
            },
            CommercialCredentialDelivery::DirectApiKeyLease { env_vars: vars },
        ] {
            assert_eq!(
                validate_commercial_lease_delivery(&delivery),
                expected,
                "{name}"
            );
        }
    }
}

#[test]
fn harness_owned_lease_fields_do_not_grant_general_launch_overrides() {
    use crate::AccountHarnessKind as Harness;
    for (harness, name) in [
        (Harness::Cursor, "CURSOR_API_KEY"),
        (Harness::GrokBuild, "GROK_API_KEY"),
    ] {
        for (field, allowed) in [
            (name.to_owned(), true),
            (name.to_ascii_lowercase(), false),
            (format!("{name}_FILE"), false),
        ] {
            let delivery = CommercialCredentialDelivery::DirectApiKeyLease {
                env_vars: Zeroizing::new(vec![(field, "fixture".into())]),
            };
            assert_eq!(
                validate_commercial_lease_delivery(&delivery),
                Err(InvalidCommercialDelivery)
            );
            assert_eq!(
                validate_commercial_lease_for_harness(&delivery, Harness::Claude),
                Err(InvalidCommercialDelivery)
            );
            assert_eq!(
                validate_commercial_lease_for_harness(&delivery, harness),
                if allowed {
                    Ok(())
                } else {
                    Err(InvalidCommercialDelivery)
                }
            );
        }
    }
    for (value, session, expected) in [
        ("1", true, Ok(())),
        ("1", false, Err(InvalidCommercialDelivery)),
        ("other", true, Err(InvalidCommercialDelivery)),
    ] {
        let mut vars = vec![("CLAUDE_CODE_USE_BEDROCK".into(), value.to_owned())];
        if session {
            vars.push(("AWS_SESSION_TOKEN".into(), "fixture".into()));
        }
        let direct = CommercialCredentialDelivery::DirectApiKeyLease {
            env_vars: Zeroizing::new(vars.clone()),
        };
        let sts = CommercialCredentialDelivery::ShortLivedCloudStsLease {
            env_vars: Zeroizing::new(vars),
            renewal_hook: Box::new(UnusedRenewal),
        };
        assert_eq!(
            validate_commercial_lease_for_harness(&direct, Harness::Claude),
            Err(InvalidCommercialDelivery)
        );
        assert_eq!(
            validate_commercial_lease_for_harness(&sts, Harness::Claude),
            expected
        );
        assert_eq!(
            validate_commercial_lease_for_harness(&sts, Harness::Antigravity),
            Err(InvalidCommercialDelivery)
        );
    }
}
