//! Strip provider metadata and leave classification to the agent adapter.
use acp_client_runtime::{ProviderCommand, ProviderUpdate};
use session_event_model::OfferedCommand;

pub(super) fn offered_commands(
    update: &ProviderUpdate,
    include: impl Fn(&ProviderCommand) -> bool,
) -> Vec<OfferedCommand> {
    let ProviderUpdate::Commands { commands, .. } = update else {
        return Vec::new();
    };
    commands
        .iter()
        .filter(|row| include(row))
        .map(|row| OfferedCommand {
            name: row.invocation_name.clone(),
            description: row.description.clone(),
            input_hint: row.input_hint.clone(),
        })
        .collect()
}

#[cfg(test)]
#[path = "offered_commands_test.rs"]
mod tests;
