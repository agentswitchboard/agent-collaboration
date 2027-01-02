//! The command tools' request objects for the rig's one session, as a client sends them.

use std::num::NonZeroU64;

use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};
use switchboard_session_calls::{
    AppendStagePieceRequest, BeginStageRequest, BodyRangeRequest, CancelStageRequest,
    CommandAction, CommandRequest, FinalizeStageRequest, PromptSettings, ReadContractVersion,
    RequestStatusRequest, StagedVerb,
};
use switchboard_session_command_service::sha256_hex;

use crate::read_ticket_fixture::{MACHINE, NOW_MS, v7};
use crate::session_command_rig::CommandRig;

/// The seven command tools, in catalog order.
pub(crate) const COMMAND_TOOLS: [&str; 7] = [
    "session_command_submit",
    "session_command_stage_begin",
    "session_command_stage_append",
    "session_command_stage_finalize",
    "session_command_stage_cancel",
    "session_command_status",
    "session_command_body_range",
];

/// The body every staged prompt here sends, in one piece.
pub(crate) const STAGED_TEXT: &str = "a prompt sent in pieces";

pub(crate) fn ticket(token: &str) -> (&'static str, String) {
    (AUTHORIZATION.as_str(), format!("SwitchboardTicket {token}"))
}

pub(crate) fn local_owner(rig: &CommandRig) -> (&'static str, String) {
    (
        AUTHORIZATION.as_str(),
        format!("LocalOwner {}", rig.owner_proof()),
    )
}

pub(crate) fn rename(rig: &CommandRig, request: u16, title: &str) -> Value {
    serde_json::to_value(CommandRequest {
        side_lease_id: None,
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::SERVED,
        request_id: v7(request).parse().expect("request id"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: NOW_MS + 60_000,
        action: CommandAction::RenameSession {
            title: title.to_owned(),
        },
    })
    .expect("command request")
}

/// A stage for a queued prompt of [`STAGED_TEXT`], under request id `request`.
pub(crate) fn begin_stage(rig: &CommandRig, request: u16) -> Value {
    serde_json::to_value(BeginStageRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::SERVED,
        request_id: v7(request).parse().expect("request id"),
        display_alias: None,
        sender_sequence: None,
        expires_at_ms: NOW_MS + 60_000,
        verb: StagedVerb::Queue,
        settings: PromptSettings::unchanged(),
        attachments: Vec::new(),
        encoded_len: NonZeroU64::new(u64::try_from(STAGED_TEXT.len()).expect("len"))
            .expect("positive"),
        sha256_hex: sha256_hex(STAGED_TEXT.as_bytes()),
        media_type: "text/plain".to_owned(),
        name: "prompt.txt".to_owned(),
        is_text: true,
    })
    .expect("begin request")
}

pub(crate) fn append_piece(rig: &CommandRig, stage_id: &str) -> Value {
    serde_json::to_value(AppendStagePieceRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::SERVED,
        stage_id: stage_id.parse().expect("stage id"),
        offset: 0,
        piece: STAGED_TEXT.to_owned(),
    })
    .expect("append request")
}

pub(crate) fn finalize_stage(rig: &CommandRig, stage_id: &str) -> Value {
    serde_json::to_value(FinalizeStageRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::SERVED,
        stage_id: stage_id.parse().expect("stage id"),
    })
    .expect("finalize request")
}

pub(crate) fn cancel_stage(rig: &CommandRig, stage_id: &str) -> Value {
    serde_json::to_value(CancelStageRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::SERVED,
        stage_id: stage_id.parse().expect("stage id"),
    })
    .expect("cancel request")
}

pub(crate) fn status(rig: &CommandRig, request: u16) -> Value {
    serde_json::to_value(RequestStatusRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::SERVED,
        request_id: v7(request).parse().expect("request id"),
    })
    .expect("status request")
}

/// A range read of body `blob_id`, from its start, up to 1 KiB.
pub(crate) fn body_range(rig: &CommandRig, blob_id: &str) -> Value {
    serde_json::to_value(BodyRangeRequest {
        address: rig.session.address().clone(),
        read_version: ReadContractVersion::SERVED,
        blob_id: blob_id.parse().expect("blob id"),
        offset: 0,
        max_bytes: 1024.try_into().expect("bytes"),
    })
    .expect("body range request")
}

/// A body id no body has.
pub(crate) fn unknown_blob() -> String {
    v7(0xb10b)
}

/// Well-formed arguments for every command tool, a stage the Router never made included.
pub(crate) fn every_tool_call(rig: &CommandRig) -> Vec<(&'static str, Value)> {
    let unknown_stage = v7(0x57a6);
    vec![
        (COMMAND_TOOLS[0], rename(rig, 0x5001, "never renamed")),
        (COMMAND_TOOLS[1], begin_stage(rig, 0x5002)),
        (COMMAND_TOOLS[2], append_piece(rig, &unknown_stage)),
        (COMMAND_TOOLS[3], finalize_stage(rig, &unknown_stage)),
        (COMMAND_TOOLS[4], cancel_stage(rig, &unknown_stage)),
        (COMMAND_TOOLS[5], status(rig, 0x5001)),
        (COMMAND_TOOLS[6], body_range(rig, &unknown_blob())),
    ]
}

/// What each tool answers a caller it never asks the command owner for: its one refusal.
pub(crate) fn refusal_of(tool: &str) -> Value {
    let refused = json!({"kind": "refused"});
    match tool {
        "session_command_stage_begin"
        | "session_command_stage_append"
        | "session_command_stage_cancel" => json!({"kind": "command", "response": refused}),
        "session_command_body_range" => json!({"kind": "ending", "ending": refused}),
        _ => refused,
    }
}

/// What each tool answers when the authority cannot check the caller's ticket now.
pub(crate) fn unavailable_of(tool: &str) -> Value {
    let unavailable = json!({"kind": "unavailable", "reason": "authorityUnavailable"});
    match tool {
        "session_command_stage_begin"
        | "session_command_stage_append"
        | "session_command_stage_cancel" => json!({"kind": "command", "response": unavailable}),
        "session_command_body_range" => json!({
            "kind": "preTargetEnding",
            "ending": {"kind": "unavailable", "machineId": MACHINE, "reason": "authorityUnavailable"},
        }),
        _ => unavailable,
    }
}
