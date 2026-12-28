use super::{
    ClientError, ConversationEnd, ConversationEvent, ConversationRecord,
    ConversationTerminalReason, Write, io,
};
pub(super) fn emit_record(event: ConversationEvent, machine: bool) -> Result<(), ClientError> {
    let record = match event {
        ConversationEvent::SessionReady(target) => ConversationRecord::SessionReady { target },
        ConversationEvent::SessionUpdate { target, update } => {
            ConversationRecord::SessionUpdate { target, update }
        }
        ConversationEvent::PermissionRequired(target) => {
            ConversationRecord::PermissionRequired { target }
        }
        ConversationEvent::PromptResult {
            target,
            end,
            result,
        } => {
            let terminal_reason = match end {
                ConversationEnd::Completed => None,
                ConversationEnd::TimedOut => Some(ConversationTerminalReason::TimedOut),
                ConversationEnd::Cancelled => Some(ConversationTerminalReason::Cancelled),
                ConversationEnd::Detached => return Ok(()),
            };
            if let Some(terminal_reason) = terminal_reason {
                let record = settlement_record(target, terminal_reason, result);
                if machine {
                    writeln!(
                        io::stdout(),
                        "{}",
                        serde_json::to_string(&record).map_err(|_| {
                            ClientError::Protocol("conversation output encoding failed")
                        })?
                    )?;
                } else {
                    writeln!(
                        io::stdout(),
                        "{}",
                        serde_json::to_string_pretty(&record).map_err(|_| {
                            ClientError::Protocol("conversation output encoding failed")
                        })?
                    )?;
                }
                return Ok(());
            }
            let effective_model = result
                .pointer("/_meta/codexRouter/effectiveModel")
                .and_then(serde_json::Value::as_str)
                .ok_or(ClientError::Protocol(
                    "effective model missing from prompt receipt",
                ))?
                .to_owned();
            let effective_effort = result
                .pointer("/_meta/codexRouter/effectiveEffort")
                .and_then(serde_json::Value::as_str)
                .ok_or(ClientError::Protocol(
                    "effective effort missing from prompt receipt",
                ))?
                .to_owned();
            let idle_seconds = result
                .pointer("/_meta/codexRouter/idleSeconds")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            let effective_access = result
                .pointer("/_meta/codexRouter/effectiveAccess")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| ClientError::Protocol("invalid effective access in prompt receipt"))?;
            let settings_observation = serde_json::from_value(
                result
                    .pointer("/_meta/codexRouter/settingsObservation")
                    .cloned()
                    .ok_or(ClientError::Protocol(
                        "settings observation missing from prompt receipt",
                    ))?,
            )
            .map_err(|_| ClientError::Protocol("invalid settings observation in prompt receipt"))?;
            let effort_change: Option<collaboration_client::protocol::EffortChange> = result
                .pointer("/_meta/codexRouter/effortChange")
                .cloned()
                .map(serde_json::from_value)
                .transpose()
                .map_err(|_| ClientError::Protocol("invalid effort change in prompt receipt"))?;
            // A changed effort is allowed, and visible: the provider's prompt
            // cache for this session cannot be reused after it.
            if let (false, Some(change)) = (machine, effort_change.as_ref()) {
                let _noted = writeln!(
                    io::stderr(),
                    "note: effort changed from {} to {}; the provider prompt cache for this session will not be reused",
                    change.previous,
                    change.requested
                );
            }
            ConversationRecord::PromptResult {
                target,
                effective_model,
                effective_effort,
                effective_access,
                settings_observation: Box::new(settings_observation),
                effort_change,
                idle_seconds,
                result,
            }
        }
    };
    let record = serde_json::to_value(record)
        .map_err(|_| ClientError::Protocol("conversation output encoding failed"))?;
    if machine {
        writeln!(io::stdout(), "{record}")?;
    } else {
        writeln!(
            io::stdout(),
            "{}",
            serde_json::to_string_pretty(&record)
                .map_err(|_| ClientError::Protocol("conversation output encoding failed"))?
        )?;
    }
    Ok(())
}

pub(super) fn settlement_record(
    target: collaboration_client::protocol::SessionRef,
    terminal_reason: ConversationTerminalReason,
    result: serde_json::Value,
) -> ConversationRecord {
    ConversationRecord::ConversationSettlement {
        target,
        terminal_reason,
        result,
    }
}
