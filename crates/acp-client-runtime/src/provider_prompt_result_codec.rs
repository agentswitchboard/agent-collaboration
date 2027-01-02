//! Decode an ACP prompt result without the SDK's closed stop-reason enum.

use crate::provider_client_contract::ExternalProviderRuntimeError;
use session_event_model::StopReason as ProviderPromptStopReason;

pub(crate) fn decode_prompt_usage(
    result: &serde_json::Value,
) -> Option<switchboard_harness_contracts::TurnTokenUsage> {
    let usage = result.get("usage")?.as_object()?;
    let count = |field: &str| usage.get(field).and_then(serde_json::Value::as_u64);
    Some(switchboard_harness_contracts::TurnTokenUsage {
        input_tokens: count("inputTokens"),
        cached_read_tokens: count("cachedReadTokens"),
        cache_write_tokens: count("cachedWriteTokens"),
        output_tokens: count("outputTokens"),
    })
}

pub(crate) fn decode_prompt_result(
    result: &serde_json::Value,
) -> Result<ProviderPromptStopReason, ExternalProviderRuntimeError> {
    let reason = result
        .get("stopReason")
        .and_then(serde_json::Value::as_str)
        .ok_or(ExternalProviderRuntimeError::FrameDecodeFailure)?;
    match reason {
        "end_turn" => Ok(ProviderPromptStopReason::EndTurn),
        "max_tokens" => Ok(ProviderPromptStopReason::MaxTokens),
        "max_turn_requests" => Ok(ProviderPromptStopReason::MaxTurnRequests),
        "refusal" => Ok(ProviderPromptStopReason::Refusal),
        "cancelled" => Ok(ProviderPromptStopReason::Cancelled),
        unknown => Ok(ProviderPromptStopReason::Unknown(
            safe_unknown_stop_reason(unknown).to_owned(),
        )),
    }
}

fn safe_unknown_stop_reason(value: &str) -> &str {
    if !value.is_empty()
        && value.len() <= 32
        && value
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte == b'_')
    {
        value
    } else {
        "unrecognized"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unknown_stop_reason_is_typed_without_exposing_untrusted_text() {
        let private_payload = "../token=synthetic-secret";
        let reason = decode_prompt_result(&serde_json::json!({"stopReason": private_payload}))
            .expect("unknown stop reason keeps the turn");
        assert_eq!(
            reason,
            ProviderPromptStopReason::Unknown("unrecognized".to_owned())
        );
        assert!(!format!("{reason:?}").contains(private_payload));
        let ordinary = decode_prompt_result(&serde_json::json!({"stopReason": "future_reason"}))
            .expect("safe unknown value is retained");
        assert_eq!(
            ordinary,
            ProviderPromptStopReason::Unknown("future_reason".to_owned())
        );
    }
}
