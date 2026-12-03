#![forbid(unsafe_code)]
#![deny(clippy::wildcard_enum_match_arm)]
//! Formats an inbox-owned wake for the harness.

use collaboration_protocol::{
    MAX_PUSH_LINE_BYTES, MachineId as ProtocolMachineId, MachineLabel, PushId, RouterLink,
    escape_push_line_field,
};
use switchboard_coordination_ports::message_tools::MachineId;
use switchboard_message_custody::wake_handover::WakeDeliveryRequest;

const WAKE_PREVIEW_SCALARS: usize = 100;
const WAKE_EXPANSION: &str = " 📖 Load full message → ";

pub fn render_wake_notice(
    machine: &MachineId,
    machine_label: &MachineLabel,
    request: &WakeDeliveryRequest,
) -> Option<String> {
    let link = RouterLink::new(
        ProtocolMachineId::try_from(machine.as_str().to_owned()).ok()?,
        PushId::try_from(request.message_id.as_str().to_owned()).ok()?,
    );
    let text = request.text.as_str();
    let total = text.chars().count();
    let mut preview: String = text.chars().take(WAKE_PREVIEW_SCALARS).collect();
    let mut shown = total.min(WAKE_PREVIEW_SCALARS);
    let original_label = machine_label.as_str();
    let mut label = original_label.to_owned();
    loop {
        let mut machine = escape_notice_field(&label).replace(" @", " \\u{40}");
        if label.len() < original_label.len() {
            machine.push('…');
        }
        let escaped = escape_notice_field(&preview);
        let omitted = total - shown;
        let line = if omitted == 0 {
            format!("⏰ Router wake @{machine} · \"{escaped}\" · {link}")
        } else {
            format!("⏰ Router wake @{machine} · \"{escaped}…\" (+{omitted}){WAKE_EXPANSION}{link}")
        };
        if line.len() <= MAX_PUSH_LINE_BYTES {
            return Some(line);
        }
        if label.chars().nth(1).is_some() {
            label.pop();
        } else if preview.pop().is_some() {
            shown -= 1;
        } else {
            return None;
        }
    }
}

fn escape_notice_field(field: &str) -> String {
    // A literal expansion prompt in a label or body is part of the preview.
    escape_push_line_field(field).replace(WAKE_EXPANSION, " \\u{1f4d6} Load full message → ")
}
