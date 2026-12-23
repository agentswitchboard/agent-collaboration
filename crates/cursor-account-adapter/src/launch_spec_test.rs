use super::*;
use hegel::generators as gs;
use reach_test_support::ReachTracker;

#[test]
fn commercial_lease_is_usable_strictly_before_expiry() {
    let mut reach = ReachTracker::new(&["before", "equal", "after"]);
    hegel::Hegel::new(|case| {
        let now = case.draw(gs::integers::<i64>());
        let expires = if case.draw(gs::booleans()) {
            now
        } else {
            case.draw(gs::integers::<i64>())
        };
        match now.cmp(&expires) {
            std::cmp::Ordering::Less => {
                assert_eq!(check_expiry(now, expires), Ok(()));
                reach.mark("before");
            }
            std::cmp::Ordering::Equal => {
                assert_eq!(check_expiry(now, expires), Err(Error::LeaseExpired));
                reach.mark("equal");
            }
            std::cmp::Ordering::Greater => {
                assert_eq!(check_expiry(now, expires), Err(Error::LeaseExpired));
                reach.mark("after");
            }
        }
    })
    .settings(hegel::Settings::new().test_cases(300))
    .run();
    reach.assert_all_reached();
}

#[test]
fn lease_injection_rejects_overrides_and_redacts_values() {
    let mut env = CursorLaunchEnvironment(Zeroizing::new(Vec::new()));
    for key in [
        "HOME",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "NO_OPEN_BROWSER",
        "PATH",
        "DYLD_INSERT_LIBRARIES",
        "LD_PRELOAD",
        "CURSOR_API_KEY_FILE",
        "OPENAI_API_KEY",
        "NODE_OPTIONS",
        "",
    ] {
        let delivery = Delivery::DirectApiKeyLease {
            env_vars: Zeroizing::new(vec![(key.into(), "secret-sentinel".into())]),
        };
        assert_eq!(env.apply_delivery(delivery), Err(Error::InvalidDelivery));
        assert!(env.entries().is_empty());
    }
    struct Hook;
    impl switchboard_account_contracts::LeaseRenewalHook for Hook {
        fn renew(&self, _: switchboard_account_contracts::LeaseId) -> CommercialLeaseOutcome {
            CommercialLeaseOutcome::HeldVaultSeamUnavailable
        }
    }
    let gateway = |endpoint: &str| Delivery::GatewayBearerLease {
        endpoint_url: endpoint.into(),
        bearer_token: Zeroizing::new("secret-sentinel".into()),
        renewal_hook: Box::new(Hook),
    };
    assert_eq!(
        env.apply_delivery(gateway("http://gateway.invalid")),
        Err(Error::InvalidDelivery)
    );
    env.apply_delivery(gateway("https://gateway.invalid"))
        .unwrap();
    assert!(
        env.entries()
            .iter()
            .any(|(k, v)| k == "CURSOR_API_KEY" && v == "secret-sentinel")
    );
    assert!(!format!("{env:?}").contains("secret-sentinel"));
    let sts = |key: &str| Delivery::ShortLivedCloudStsLease {
        env_vars: Zeroizing::new(vec![(key.into(), "sts-sentinel".into())]),
        renewal_hook: Box::new(Hook),
    };
    assert_eq!(env.apply_delivery(sts("PATH")), Err(Error::InvalidDelivery));
    env.apply_delivery(sts("AWS_SESSION_TOKEN")).unwrap();
    assert!(
        env.entries()
            .iter()
            .any(|(k, v)| k == "AWS_SESSION_TOKEN" && v == "sts-sentinel")
    );
    assert!(!format!("{env:?}").contains("sts-sentinel"));
}
