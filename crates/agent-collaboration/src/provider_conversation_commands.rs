//! Shared reporting for durable conversation operation commands.
use collaboration_client::ClientError;
use collaboration_client::protocol::{
    ConversationOperationFailure, ConversationOperationFailureKind, OperationId,
};
use std::io::Write;

pub(crate) fn report_success(value: serde_json::Value, json_output: bool) -> i32 {
    let value = crate::endpoint_commands::result_envelope(value);
    let rendered = if json_output {
        value.to_string()
    } else {
        serde_json::to_string_pretty(&value).unwrap_or_default()
    };
    if writeln!(std::io::stdout(), "{rendered}").is_ok() {
        0
    } else {
        3
    }
}

pub(crate) fn report_client_failure(
    error: ClientError,
    operation_id: &OperationId,
    may_have_dispatched: bool,
    json_output: bool,
) -> i32 {
    if let Some(failure) = error.conversation_failure() {
        return report_typed_failure(&failure, json_output);
    }
    let (kind, stage, effect, exit) = if may_have_dispatched {
        ("outcomeUnknown", "settlement", "unknown", 5)
    } else {
        ("unavailable", "binding", "none", 3)
    };
    let failure = serde_json::json!({
        "kind":kind,"stage":stage,"effect":effect,"message":error.to_string(),
        "operationId":operation_id
    });
    let rendered = if json_output {
        serde_json::json!({"kind":"error","error":failure}).to_string()
    } else {
        format!("Error: {kind}\nOperation ID: {operation_id:?}\n{error}")
    };
    let _written = if json_output {
        writeln!(std::io::stdout(), "{rendered}")
    } else {
        writeln!(std::io::stderr(), "{rendered}")
    };
    exit
}

fn report_typed_failure(failure: &ConversationOperationFailure, json_output: bool) -> i32 {
    let exit = match failure.kind {
        ConversationOperationFailureKind::InvalidRequest
        | ConversationOperationFailureKind::InvalidSetting
        | ConversationOperationFailureKind::UnsupportedCapability
        | ConversationOperationFailureKind::ProtocolViolation => 2,
        ConversationOperationFailureKind::Overloaded
        | ConversationOperationFailureKind::AuthenticationRequired
        | ConversationOperationFailureKind::Unavailable => 3,
        ConversationOperationFailureKind::PermissionRejected
        | ConversationOperationFailureKind::SettingsUnresolved
        | ConversationOperationFailureKind::Busy
        | ConversationOperationFailureKind::NotFound
        | ConversationOperationFailureKind::CrossWorkspaceDelegateDenied
        | ConversationOperationFailureKind::MachineOwnerNotMember
        | ConversationOperationFailureKind::CreatorNotAllowed
        | ConversationOperationFailureKind::Ambiguous
        | ConversationOperationFailureKind::DefaultNotAllowed
        | ConversationOperationFailureKind::NoAllowedWorkspace
        | ConversationOperationFailureKind::LegacySettingsSection
        | ConversationOperationFailureKind::StaleGeneration
        | ConversationOperationFailureKind::ProviderSessionNotFound
        | ConversationOperationFailureKind::ProviderRejected
        | ConversationOperationFailureKind::CannotSteer
        | ConversationOperationFailureKind::NoActiveTurn => 4,
        ConversationOperationFailureKind::OutcomeUnknown => 5,
    };
    let rendered = if json_output {
        serde_json::json!({"kind":"error","error":failure}).to_string()
    } else {
        format!("Error: {:?}\n{:?}", failure.kind, failure.message)
    };
    let _written = if json_output {
        writeln!(std::io::stdout(), "{rendered}")
    } else {
        writeln!(std::io::stderr(), "{rendered}")
    };
    exit
}

pub(crate) fn write_wait_warnings(
    result: &collaboration_client::protocol::ConversationOperationWaitResult,
) -> std::io::Result<()> {
    use collaboration_client::protocol::{
        ConversationOperationSettlement, ConversationOperationWaitOutput,
    };
    if let ConversationOperationWaitOutput::Available {
        settlement:
            ConversationOperationSettlement::Loaded {
                effective_settings, ..
            }
            | ConversationOperationSettlement::Resumed {
                effective_settings, ..
            },
    } = &result.output
    {
        write_restore_warnings(std::io::stderr(), &effective_settings.not_restored)?;
    }
    Ok(())
}

pub(crate) fn write_restore_warnings(
    mut output: impl Write,
    choices: &[collaboration_client::protocol::ProviderSettingNotRestored],
) -> std::io::Result<()> {
    use collaboration_client::protocol::{ProviderRestoreReason, ProviderSettingName};
    for choice in choices {
        let setting = match choice.setting {
            ProviderSettingName::Mode => "mode",
            ProviderSettingName::Model => "model",
            ProviderSettingName::Effort => "effort",
            ProviderSettingName::Fast => "fast",
        };
        let reason = match choice.reason {
            ProviderRestoreReason::NotOffered => "the agent does not offer it",
            ProviderRestoreReason::Refused => "the agent refused it",
            ProviderRestoreReason::ReportedOther => "the agent reported another value",
            ProviderRestoreReason::Unconfirmed => "the agent did not confirm it",
            ProviderRestoreReason::NoAnswer => "the agent did not answer",
            ProviderRestoreReason::NotInSafeModes => "the mode is outside the allowed safe modes",
            ProviderRestoreReason::AgentFellBack => "the agent fell back to another mode",
        };
        let wanted = choice.wanted.replace(char::is_control, " ");
        writeln!(output, "{setting} {wanted} was not restored: {reason}")?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "provider_conversation_commands_test.rs"]
mod tests;
