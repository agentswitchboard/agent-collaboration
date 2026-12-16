//! Shared interpretation of a native thread lookup. Each caller owns its load policy.
use codex_native_integration::NativeConnectionError as Error;
use provider_session_machines::native_scheduled_prompt::NativeResumeObservation as Resume;
use serde_json::Value;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum NativeThreadStatus {
    NotLoaded,
    Idle,
    Active,
    Other,
}

pub(crate) fn missing_not_loaded(code: i64, error: Option<&Value>, thread_id: &str) -> bool {
    code == -32600
        && error
            .and_then(|error| error.get("message"))
            .and_then(Value::as_str)
            == Some(format!("thread not loaded: {thread_id}").as_str())
}

pub(crate) fn thread_status(response: &Value, thread_id: &str) -> Option<NativeThreadStatus> {
    if response.pointer("/thread/id")?.as_str()? != thread_id {
        return None;
    }
    Some(match response.pointer("/thread/status/type")?.as_str()? {
        "notLoaded" => NativeThreadStatus::NotLoaded,
        "idle" => NativeThreadStatus::Idle,
        "active" => NativeThreadStatus::Active,
        _ => NativeThreadStatus::Other,
    })
}

pub(crate) fn resume_status(result: Result<Value, Error>, thread: &str) -> Resume {
    let response = match result {
        Ok(response) => response,
        Err(Error::Rejected { .. }) => return Resume::Rejected,
        Err(_) => return Resume::TransportUnavailable,
    };
    match thread_status(&response, thread) {
        Some(NativeThreadStatus::Active) => Resume::ActiveOrInProgressTurn,
        Some(NativeThreadStatus::NotLoaded) => Resume::NotLoaded,
        Some(NativeThreadStatus::Idle) => {
            let Some(turns) = response.pointer("/thread/turns").and_then(Value::as_array) else {
                return Resume::OtherOrInvalid;
            };
            if turns
                .iter()
                .any(|turn| turn.get("status").and_then(Value::as_str) == Some("inProgress"))
            {
                Resume::ActiveOrInProgressTurn
            } else {
                Resume::IdleNoInProgressTurn
            }
        }
        Some(NativeThreadStatus::Other) | None => Resume::OtherOrInvalid,
    }
}

pub(crate) fn turn_status(
    message: &Value,
) -> provider_session_machines::native_scheduled_prompt::NativeTurnStatus {
    use provider_session_machines::native_scheduled_prompt::NativeTurnStatus as Turn;
    match message
        .pointer("/params/turn/status")
        .and_then(Value::as_str)
    {
        Some("completed") => Turn::Completed,
        Some("interrupted") => Turn::Interrupted,
        Some("failed") => Turn::Failed,
        _ => Turn::Other,
    }
}
