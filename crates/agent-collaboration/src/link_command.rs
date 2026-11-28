//! One carried command of a Central-backed command group: its verb, and the removed inputs its
//! tool refuses by name. Each group declares its commands with this; the group table in
//! `link_command_groups` collects them.
use collaboration_client::protocol::link_tool_result::RemovedField;

/// One carried command: its verb and the removed inputs its tool refuses by name.
pub(crate) struct LinkCommand {
    pub(crate) verb: &'static str,
    pub(crate) removed_inputs: &'static [(&'static str, RemovedField)],
}
