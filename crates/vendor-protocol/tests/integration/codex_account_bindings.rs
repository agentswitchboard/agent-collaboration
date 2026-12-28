use serde_json::{Value, json};
use vendor_protocol::codex::{
    Account, AccountLoginCompletedNotification, AccountRateLimitsUpdatedNotification,
    AccountRoutingOverride, AccountUpdatedNotification, AuthMode, CancelLoginAccountParams,
    CancelLoginAccountStatus, CodexRequest, CodexServerNotification, DesktopOnboardingEntrypoint,
    GetAccountParams, GetAccountRateLimitsParams, LoginAccountParams, LoginAccountResponse,
    LogoutAccountParams, LogoutAccountResponse, NullableGetAccountRateLimitsParams, PlanType,
    RateLimitReachedType,
};

#[expect(
    clippy::expect_used,
    reason = "Valid literal account fixtures must round-trip."
)]
fn round_trip<Payload: serde::Serialize>(
    wire: Value,
    decode: impl FnOnce(&[u8]) -> serde_json::Result<Payload>,
) -> Payload {
    let payload = decode(wire.to_string().as_bytes()).expect("valid account payload");
    assert_eq!(
        serde_json::to_value(&payload).expect("serialized account payload"),
        wire
    );
    payload
}

fn request_from_wire<Request: CodexRequest>(method: &str, wire: Value) -> Request {
    assert_eq!(Request::METHOD, method);
    round_trip(wire, |bytes| serde_json::from_slice(bytes))
}

fn response_from_wire<Request: CodexRequest>(wire: Value) -> Request::Response {
    round_trip(wire, Request::decode_response)
}

#[test]
fn login_round_trips_all_six_request_tags_and_five_response_tags() {
    for wire in [
        json!({"type":"apiKey","apiKey":"fixture"}),
        json!({"type":"chatgpt","appBrand":"codex","codexStreamlinedLogin":true,"useHostedLoginSuccessPage":false}),
        json!({"type":"chatgptDeviceCode"}),
        json!({"type":"chatgptAuthTokens","accessToken":"fixture","chatgptAccountId":"workspace","chatgptPlanType":null}),
        json!({"type":"amazonBedrock","apiKey":"fixture","region":"region"}),
        json!({"type":"amazonBedrockAccessKeys","accessKeyId":"fixture","region":"region","secretAccessKey":"fixture","sessionToken":null}),
    ] {
        request_from_wire::<LoginAccountParams>("account/login/start", wire);
    }

    for wire in [
        json!({"type":"apiKey"}),
        json!({"type":"chatgpt","loginId":"login","authUrl":"https://example.invalid/login"}),
        json!({"type":"chatgptDeviceCode","loginId":"login","userCode":"code","verificationUrl":"https://example.invalid/verify"}),
        json!({"type":"chatgptAuthTokens"}),
        json!({"type":"amazonBedrock"}),
    ] {
        let _: LoginAccountResponse = response_from_wire::<LoginAccountParams>(wire);
    }
    assert!(serde_json::from_str::<LoginAccountParams>(r#"{"type":"apiKey"}"#).is_err());
    assert!(
        LoginAccountParams::decode_response(br#"{"type":"chatgptDeviceCode","loginId":"login"}"#)
            .is_err()
    );
    assert!(LoginAccountParams::decode_response(br#"{"type":"amazonBedrockAccessKeys"}"#).is_err());
}

#[test]
fn cancel_requires_a_login_id_and_decodes_only_known_statuses() {
    let request = request_from_wire::<CancelLoginAccountParams>(
        "account/login/cancel",
        json!({"loginId":"login"}),
    );
    assert_eq!(request.login_id, "login");
    for (tag, expected) in [
        ("canceled", CancelLoginAccountStatus::Canceled),
        ("notFound", CancelLoginAccountStatus::NotFound),
    ] {
        let reply = response_from_wire::<CancelLoginAccountParams>(json!({"status":tag}));
        assert_eq!(reply.status, expected);
    }
    assert!(serde_json::from_str::<CancelLoginAccountParams>("{}").is_err());
    assert!(CancelLoginAccountParams::decode_response(br#"{"status":"unknown"}"#).is_err());
}

#[test]
fn logout_accepts_only_null_params_and_an_open_object_response() {
    assert_eq!(
        request_from_wire::<LogoutAccountParams>("account/logout", Value::Null),
        LogoutAccountParams
    );
    assert!(serde_json::from_str::<LogoutAccountParams>("{}").is_err());
    assert_eq!(
        response_from_wire::<LogoutAccountParams>(json!({})),
        LogoutAccountResponse {}
    );
    assert_eq!(
        LogoutAccountParams::decode_response(br#"{"future":true}"#).unwrap(),
        LogoutAccountResponse {}
    );
    for invalid in ["null", "[]", "false", "42", r#""text""#] {
        assert!(
            LogoutAccountParams::decode_response(invalid.as_bytes()).is_err(),
            "{invalid}"
        );
    }
}

#[test]
fn account_read_preserves_refresh_routing_and_required_nullable_email() {
    let request =
        request_from_wire::<GetAccountParams>("account/read", json!({"refreshToken":true}));
    assert_eq!(request.refresh_token, Some(true));
    let reply = response_from_wire::<GetAccountParams>(json!({
        "account":{"type":"chatgpt","email":null,"planType":"plus","workspaceName":"display"},
        "requiresOpenaiAuth":true,
        "workspaceRouting":{"chatgptAccountId":"workspace","backendOrigin":"https://example.invalid","accountRoutingOverride":"NO_CONSTRAINT"}
    }));
    let routing = reply.workspace_routing.flatten().unwrap();
    assert_eq!(routing.chatgpt_account_id, "workspace");
    assert_eq!(
        routing.account_routing_override,
        AccountRoutingOverride::NoConstraint
    );
    let Some(Account::Chatgpt(account)) = reply.account.flatten() else {
        panic!("expected ChatGPT account");
    };
    assert_eq!(account.email, None);
    assert_eq!(account.plan_type, PlanType::Plus);
    assert!(
        GetAccountParams::decode_response(
            br#"{"account":{"type":"chatgpt","planType":"plus"},"requiresOpenaiAuth":true}"#
        )
        .is_err()
    );

    for account in [
        json!({"type":"apiKey"}),
        json!({"type":"amazonBedrock","usesCodexManagedCredentials":true}),
        json!({"type":"gcp"}),
        Value::Null,
    ] {
        response_from_wire::<GetAccountParams>(
            json!({"account":account,"requiresOpenaiAuth":false}),
        );
    }
}

#[test]
fn rate_limit_read_supports_null_and_explicit_capabilities() {
    let method = "account/rateLimits/read";
    assert_eq!(
        request_from_wire::<NullableGetAccountRateLimitsParams>(method, Value::Null),
        NullableGetAccountRateLimitsParams(None)
    );
    assert_eq!(
        request_from_wire::<NullableGetAccountRateLimitsParams>(
            method,
            json!({"excludeResetCreditDetails":false,"supportsLunaReserve":true})
        ),
        NullableGetAccountRateLimitsParams(Some(GetAccountRateLimitsParams {
            exclude_reset_credit_details: Some(false),
            supports_luna_reserve: Some(true),
            thread_id: None,
        }))
    );
    assert!(serde_json::from_str::<NullableGetAccountRateLimitsParams>("[]").is_err());
    assert!(NullableGetAccountRateLimitsParams::decode_response(br#"{}"#).is_err());
}

#[test]
fn rate_limit_reply_preserves_presence_per_bucket_and_original_upsell_numbers() {
    let banner =
        r#"{"large_count":18446744073709551617,"fraction":0.12345678901234567890123456789}"#;
    let wire = format!(
        r#"{{
        "ordinaryUsageAllowed":false,
        "rateLimits":{{"spendControlReached":true,"rateLimitReachedType":"rate_limit_reached"}},
        "rateLimitsByLimitId":{{"codex":{{"primary":{{"usedPercent":100}},"spendControlReached":null}}}},
        "rateLimitResetCredits":{{"availableCount":2,"credits":null}},
        "rateLimitUpsell":{banner}
    }}"#
    );
    let reply = NullableGetAccountRateLimitsParams::decode_response(wire.as_bytes()).unwrap();
    assert_eq!(reply.ordinary_usage_allowed, Some(Some(false)));
    assert_eq!(reply.rate_limits.spend_control_reached, Some(Some(true)));
    assert_eq!(
        reply.rate_limits.rate_limit_reached_type,
        Some(Some(RateLimitReachedType::RateLimitReached))
    );
    let buckets = reply
        .rate_limits_by_limit_id
        .as_ref()
        .and_then(Option::as_ref)
        .unwrap();
    assert_eq!(buckets["codex"].spend_control_reached, Some(None));
    assert_eq!(
        buckets["codex"]
            .primary
            .as_ref()
            .and_then(Option::as_ref)
            .unwrap()
            .used_percent,
        100
    );
    assert_eq!(reply.rate_limit_upsell.as_ref().unwrap().as_json(), banner);
    let encoded = serde_json::to_string(&reply).unwrap();
    assert!(encoded.contains(banner));
    assert_eq!(
        NullableGetAccountRateLimitsParams::decode_response(encoded.as_bytes()).unwrap(),
        reply
    );
}

#[test]
fn account_events_decode_by_method_and_distinguish_null_from_omission() {
    assert_eq!(AccountUpdatedNotification::METHOD, "account/updated");
    let updated =
        AccountUpdatedNotification::decode_params(br#"{"authMode":"chatgpt","planType":null}"#)
            .unwrap();
    assert_eq!(updated.auth_mode, Some(Some(AuthMode::Chatgpt)));
    assert_eq!(updated.plan_type, Some(None));
    assert!(AccountUpdatedNotification::decode_params(br#"{"authMode":"invalid"}"#).is_err());

    assert_eq!(
        AccountRateLimitsUpdatedNotification::METHOD,
        "account/rateLimits/updated"
    );
    let sparse = AccountRateLimitsUpdatedNotification::decode_params(
        br#"{"rateLimits":{"limitId":"codex","spendControlReached":false}}"#,
    )
    .unwrap();
    assert_eq!(sparse.rate_limits.spend_control_reached, Some(Some(false)));
    assert_eq!(sparse.rate_limits.primary, None);
    assert!(AccountRateLimitsUpdatedNotification::decode_params(b"{}").is_err());

    assert_eq!(
        AccountLoginCompletedNotification::METHOD,
        "account/login/completed"
    );
    let completed = AccountLoginCompletedNotification::decode_params(
        br#"{"loginId":"login","success":true,"onboardingEntrypoint":"life_sciences"}"#,
    )
    .unwrap();
    assert!(completed.success);
    assert_eq!(completed.login_id.flatten().as_deref(), Some("login"));
    assert_eq!(
        completed.onboarding_entrypoint.flatten(),
        Some(DesktopOnboardingEntrypoint::LifeSciences)
    );
    assert!(AccountLoginCompletedNotification::decode_params(br#"{"loginId":"login"}"#).is_err());
}

#[test]
fn account_replies_and_events_cannot_be_interchanged() {
    trybuild::TestCases::new()
        .compile_fail("tests/integration/codex_account_bindings/wrong_payload.rs");
}
