use crate::CodexAdapterError as Error;
use serde_json::Value;
use sha2::{Digest, Sha512};
use switchboard_account_contracts::{
    AccountHarnessKind, AccountProfileId, AuthProbeResult, BucketQuotaHealth, CeremonyId,
    CreditBalance, CreditsSummary, LocalPrincipalDigest, OnboardingChallenge, PrincipalSlotId,
    ProfileQuotaHealth, QuotaWindow, RateLimitReachedType,
};
pub use vendor_protocol::codex::TurnError;
use vendor_protocol::codex::{
    self, Account, AccountLoginCompletedNotification, AccountRateLimitsUpdatedNotification,
    AccountUpdatedNotification, CodexServerNotification, GetAccountParams,
    GetAccountRateLimitsResponse, GetAccountResponse, LoginAccountParams, LoginAccountResponse,
    NullableGetAccountRateLimitsParams, RateLimitSnapshot, RateLimitWindow,
};
use zeroize::Zeroizing;

/// Only a typed app-server refusal can invalidate a managed login.
pub fn login_refused(error: &TurnError) -> bool {
    matches!(
        &error.codex_error_info,
        Some(Some(codex::CodexErrorInfo::Known(
            codex::CodexErrorInfoTag::Unauthorized
        )))
    )
}

pub(crate) const MAX_FRAME: usize = 16 * 1024 * 1024;
pub(crate) fn invalid(reason: &'static str) -> Error {
    Error::ProtocolViolation { reason }
}

pub enum JsonRpcFrame {
    Response { id: Value, result: Value },
    Error { id: Value, code: i64 },
    Notification(CodexWireNotification),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountUpdateSignal {
    SignedOut,
    AuthChanged,
}

pub enum CodexWireNotification {
    LoginCompleted(Box<AccountLoginCompletedNotification>),
    Account(AccountUpdateSignal),
    RateLimits(Box<AccountRateLimitsUpdatedNotification>),
    Other,
}

pub fn decode_json_rpc_response(frame: &[u8]) -> Result<JsonRpcFrame, Error> {
    if frame.len() > MAX_FRAME {
        return Err(invalid("oversized frame"));
    }
    let mut object: serde_json::Map<String, Value> =
        serde_json::from_slice(frame).map_err(|_| invalid("invalid envelope"))?;
    if object
        .get("jsonrpc")
        .is_some_and(|version| version != "2.0")
    {
        return Err(invalid("invalid JSON-RPC version"));
    }
    if let Some(method) = object.remove("method") {
        if ["id", "error", "result"]
            .iter()
            .any(|key| object.contains_key(*key))
        {
            return Err(invalid("ambiguous notification"));
        }
        let params = object
            .remove("params")
            .filter(Value::is_object)
            .ok_or_else(|| invalid("notification params"))?;
        let event = match method.as_str().ok_or_else(|| invalid("method"))? {
            AccountLoginCompletedNotification::METHOD => {
                CodexWireNotification::LoginCompleted(Box::new(
                    serde_json::from_value(params)
                        .map_err(|_| invalid("account/login/completed"))?,
                ))
            }
            AccountUpdatedNotification::METHOD => {
                CodexWireNotification::Account(map_account_updated(
                    serde_json::from_value(params).map_err(|_| invalid("account/updated"))?,
                ))
            }
            AccountRateLimitsUpdatedNotification::METHOD => {
                CodexWireNotification::RateLimits(Box::new(
                    serde_json::from_value(params)
                        .map_err(|_| invalid("account/rateLimits/updated"))?,
                ))
            }
            _ => CodexWireNotification::Other,
        };
        return Ok(JsonRpcFrame::Notification(event));
    }
    let id = object
        .remove("id")
        .filter(|id| id.is_string() || id.is_i64())
        .ok_or_else(|| invalid("response id"))?;
    if object.contains_key("params") {
        return Err(invalid("response params"));
    }
    match (object.remove("result"), object.remove("error")) {
        (Some(result), None) => Ok(JsonRpcFrame::Response { id, result }),
        (None, Some(error)) if error.get("message").is_some_and(Value::is_string) => {
            Ok(JsonRpcFrame::Error {
                id,
                code: error
                    .get("code")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| invalid("error code"))?,
            })
        }
        _ => Err(invalid("expected one result or error")),
    }
}

pub fn encode_account_read_params(refresh_token: bool) -> GetAccountParams {
    GetAccountParams {
        refresh_token: Some(refresh_token),
    }
}
pub fn encode_rate_limits_read_params() -> NullableGetAccountRateLimitsParams {
    NullableGetAccountRateLimitsParams(None)
}

pub fn map_account_read(
    resp: GetAccountResponse,
    expected_digest: Option<&LocalPrincipalDigest>,
    principal_slot_id: PrincipalSlotId,
) -> Result<AuthProbeResult, Error> {
    let account = match resp.account.flatten() {
        None => return Ok(AuthProbeResult::SignedOut),
        Some(Account::Chatgpt(account)) => account,
        Some(Account::ApiKey(_) | Account::AmazonBedrock(_) | Account::Gcp(_)) => {
            return Ok(AuthProbeResult::ReauthRequired {
                reason: "ChatGPT account required".into(),
            });
        }
    };
    let route = resp
        .workspace_routing
        .flatten()
        .filter(|r| !r.chatgpt_account_id.trim().is_empty())
        .ok_or_else(|| invalid("missing account identity"))?;
    let digest = Sha512::new()
        .chain_update(b"chatgpt:")
        .chain_update(route.chatgpt_account_id)
        .chain_update(b":")
        .chain_update(account.email.unwrap_or_default())
        .finalize();
    let local_digest = LocalPrincipalDigest::try_from(format!("{digest:x}"))
        .map_err(|_| invalid("invalid principal"))?;
    if let Some(expected) = expected_digest
        && expected != &local_digest
    {
        return Ok(AuthProbeResult::PrincipalMismatch {
            expected: expected.clone(),
            observed: local_digest,
        });
    }
    let plan_type = serde_json::to_value(account.plan_type)
        .map_err(|_| invalid("plan"))?
        .as_str()
        .map(str::to_owned);
    Ok(AuthProbeResult::Authenticated {
        local_digest,
        principal_slot_id,
        auth_mode: "chatgpt".into(),
        plan_type,
    })
}

#[derive(serde::Serialize)]
pub struct CentralProfileSnapshot {
    profile_id: AccountProfileId,
    harness: AccountHarnessKind,
    principal_slot_id: PrincipalSlotId,
    auth_mode: &'static str,
    plan_type: codex::PlanType,
}

impl CentralProfileSnapshot {
    pub fn chatgpt(
        profile_id: AccountProfileId,
        principal_slot_id: PrincipalSlotId,
        plan_type: codex::PlanType,
    ) -> Self {
        Self {
            profile_id,
            harness: AccountHarnessKind::Codex,
            principal_slot_id,
            auth_mode: "chatgpt",
            plan_type,
        }
    }
}

fn reset_ms(window: &RateLimitWindow) -> Result<Option<i64>, Error> {
    window
        .resets_at
        .flatten()
        .map(|s| s.checked_mul(1000).ok_or_else(|| invalid("reset overflow")))
        .transpose()
}

fn usage(window: &RateLimitWindow) -> Result<u8, Error> {
    u8::try_from(window.used_percent)
        .ok()
        .filter(|v| *v <= 100)
        .ok_or_else(|| invalid("usedPercent"))
}

fn map_snapshot(
    limits: RateLimitSnapshot,
    observed_at_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let mut windows = Vec::new();
    for window in [limits.primary.flatten(), limits.secondary.flatten()]
        .into_iter()
        .flatten()
    {
        let minutes = window
            .window_duration_mins
            .flatten()
            .and_then(|v| u32::try_from(v).ok())
            .ok_or_else(|| invalid("windowDurationMins"))?;
        windows.push(
            QuotaWindow::from_minutes(minutes, usage(&window)?, reset_ms(&window)?)
                .map_err(|_| invalid("quota window"))?,
        );
    }
    let rate_limit_reached_type = limits
        .rate_limit_reached_type
        .flatten()
        .map(|kind| match kind {
            codex::RateLimitReachedType::RateLimitReached => {
                RateLimitReachedType::OrdinaryQuotaReached
            }
            codex::RateLimitReachedType::WorkspaceOwnerUsageLimitReached
            | codex::RateLimitReachedType::WorkspaceMemberUsageLimitReached => {
                RateLimitReachedType::AccountQuota
            }
            codex::RateLimitReachedType::WorkspaceOwnerCreditsDepleted
            | codex::RateLimitReachedType::WorkspaceMemberCreditsDepleted => {
                RateLimitReachedType::SpendLimit
            }
        });
    let credits_availability = limits.credits.flatten().map(|credits| {
        if credits.unlimited {
            return CreditsSummary::Unlimited;
        }
        if !credits.has_credits {
            return CreditsSummary::None;
        }
        match credits.balance.flatten() {
            None => CreditsSummary::AvailableUnknownBalance,
            Some(raw) => match CreditBalance::new(raw) {
                Ok(balance) if balance.is_positive() => CreditsSummary::Limited { balance },
                _ => CreditsSummary::None,
            },
        }
    });
    Ok(ProfileQuotaHealth {
        observed_at_ms,
        windows,
        rate_limit_reached_type,
        spend_control_reached: limits.spend_control_reached.flatten(),
        credits_unlimited: credits_availability
            .as_ref()
            .map(|c| *c == CreditsSummary::Unlimited),
        credits_availability,
        ..Default::default()
    })
}

pub fn map_rate_limits_read(
    resp: GetAccountRateLimitsResponse,
    observed_at_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    let mut health = map_snapshot(resp.rate_limits, observed_at_ms)?;
    health.ordinary_usage_allowed = resp.ordinary_usage_allowed.flatten();
    for (id, bucket) in resp.rate_limits_by_limit_id.flatten().unwrap_or_default() {
        if id.trim().is_empty() {
            return Err(invalid("empty bucket"));
        }
        let mut peak = None;
        for window in [bucket.primary.flatten(), bucket.secondary.flatten()]
            .into_iter()
            .flatten()
        {
            let used = usage(&window)?;
            let reset = reset_ms(&window)?;
            if peak.is_none_or(|(prior, _)| used > prior) {
                peak = Some((used, reset));
            }
        }
        let (used, reset) = peak.unzip();
        let blocked = bucket.spend_control_reached.flatten() == Some(true)
            || bucket.rate_limit_reached_type.flatten().is_some();
        let remaining = if blocked {
            Some(0)
        } else {
            used.map(|v| 100 - v)
        };
        let mapped = BucketQuotaHealth::new(id.clone(), used, remaining, reset.flatten())
            .map_err(|_| invalid("bucket usage"))?;
        health.buckets.insert(id, mapped);
    }
    Ok(health)
}

pub fn map_rate_limits_updated(
    notif: AccountRateLimitsUpdatedNotification,
    observed_at_ms: i64,
) -> Result<ProfileQuotaHealth, Error> {
    map_snapshot(notif.rate_limits, observed_at_ms)
}

pub fn map_account_updated(notif: AccountUpdatedNotification) -> AccountUpdateSignal {
    if notif.auth_mode == Some(None) {
        AccountUpdateSignal::SignedOut
    } else {
        AccountUpdateSignal::AuthChanged
    }
}

pub(crate) fn validate_api_key(key: &str) -> Result<(), Error> {
    if key.is_empty()
        || key.len() > switchboard_credential_custody::MAX_ONBOARDING_SECRET_BYTES
        || key
            .chars()
            .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(invalid("invalid API key"));
    }
    Ok(())
}

pub fn validate_login_start_params(params: &LoginAccountParams) -> Result<(), Error> {
    match params {
        LoginAccountParams::ChatgptAuthTokens(_) => Err(Error::ForbiddenAuthTokenInjection),
        LoginAccountParams::ChatgptDeviceCode(_) => Ok(()),
        LoginAccountParams::ApiKey(params) => validate_api_key(&params.api_key),
        LoginAccountParams::Chatgpt(_)
        | LoginAccountParams::AmazonBedrock(_)
        | LoginAccountParams::AmazonBedrockAccessKeys(_) => {
            Err(invalid("unsupported login method"))
        }
    }
}

pub fn map_device_code_login_response(
    resp: LoginAccountResponse,
    expires_at_ms: i64,
    _ceremony_id: CeremonyId,
) -> Result<OnboardingChallenge, Error> {
    let LoginAccountResponse::ChatgptDeviceCode(code) = resp else {
        return Err(invalid("unexpected login response"));
    };
    let user_code = Zeroizing::new(code.user_code);
    if user_code.trim().is_empty()
        || code.verification_url.trim().is_empty()
        || code.login_id.trim().is_empty()
    {
        return Err(invalid("incomplete device challenge"));
    }
    Ok(OnboardingChallenge::DeviceCode {
        verification_uri: code.verification_url,
        user_code,
        expires_at_ms,
    })
}

#[cfg(test)]
#[path = "wire_test.rs"]
mod tests;
