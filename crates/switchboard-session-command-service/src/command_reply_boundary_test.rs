//! Frozen wire lists from v0.1.256 command_receipt.rs and command_reply.rs.
use super::{Version, command_reply, stage_reply, status_reply};
use crate::command_values::unrecorded;
use serde_json::Value;
use switchboard_session_calls::{
    CommandEnding as End, CommandResponse, ForkedSession, QueueChange, RequestStanding,
    RequestStatusOutcome, RequestStatusResponse, StageResponse,
};
use switchboard_session_payloads::CommandRefusalCode as Code;
use workspace_ids::{AttachmentGeneration, SessionReadAddress};

const ID: &str = "0190f5d6-0000-7000-8000-00000000000a";
const REASONS: &[&str] = &[
    "requestIdConflict",
    "requestRetired",
    "requestExpired",
    "outOfOrder",
    "stateExpired",
    "sessionStateChanged",
    "turnRunning",
    "noRunningTurn",
    "turnEnded",
    "steerUnsupported",
    "queueFull",
    "versionMismatch",
    "turnAlreadyEnded",
    "recordingBehind",
    "stopNotSettled",
    "permissionWithdrawn",
    "forkUnsupported",
    "rewindUnsupported",
    "emptyTitle",
    "agentRenameUnsupported",
    "contentUnsupported",
    "promptTooLarge",
    "stageRetired",
    "stageMismatch",
    "historyNotRestored",
    "bodyHashMismatch",
    "unknownEntry",
];
const ENDINGS: &[&str] = &[
    "received",
    "queued",
    "started",
    "steered",
    "mayHaveHappened",
    "stopRequested",
    "stopRequestedRecordingUnavailable",
    "queueChanged",
    "beingDelivered",
    "alreadyPlaced",
    "renamed",
    "forked",
    "refused",
];

fn address() -> SessionReadAddress {
    SessionReadAddress {
        machine_id: ID.parse().expect("machine"),
        session_id: "parent".parse().expect("session"),
        attachment_generation: AttachmentGeneration::INITIAL,
    }
}

fn decode_command(bytes: &[u8]) -> Value {
    let reply: Value = serde_json::from_slice(bytes).expect("JSON");
    if reply["kind"] == "refused" {
        return reply;
    }
    assert_eq!(reply["kind"], "answered");
    let end = &reply["ending"];
    assert!(
        ENDINGS.contains(&end["kind"].as_str().expect("ending")),
        "{end}"
    );
    if end["kind"] == "refused" {
        assert!(
            REASONS.contains(&end["reason"].as_str().expect("reason")),
            "{end}"
        );
    }
    reply
}

fn round_trip(ending: End) -> Value {
    let full = CommandResponse::Answered {
        address: address(),
        request_id: ID.parse().expect("id"),
        ending,
    };
    assert_eq!(command_reply(Version::V2, full.clone()), full);
    let reply = command_reply(Version::V1, full.clone());
    let decoded = decode_command(&serde_json::to_vec(&reply).expect("command"));
    let stage = stage_reply(Version::V1, StageResponse::Command { response: full });
    let bytes = serde_json::to_vec(&stage).expect("stage");
    let stage: Value = serde_json::from_slice(&bytes).expect("JSON");
    assert_eq!(stage["kind"], "command");
    assert_eq!(
        decode_command(&serde_json::to_vec(&stage["response"]).expect("nested")),
        decoded
    );
    decoded
}

#[test]
fn required_reasons_keep_the_true_next_move_and_optional_ones_disappear() {
    for reason in REASONS.iter().copied().chain([
        "compactUnsupported",
        "forkUnavailable",
        "forkRefused",
        "sessionClosed",
        "sessionArchived",
        "sessionEnded",
    ]) {
        let code: Code = serde_json::from_value(Value::from(reason)).expect("code");
        let answer = unrecorded(code);
        let original = serde_json::to_value(&answer).expect("true ending");
        let projected = round_trip(answer);
        if reason == "compactUnsupported" {
            assert_eq!(projected["kind"], "refused");
        } else {
            let expected = match reason {
                "forkUnavailable" | "forkRefused" => "forkUnsupported",
                "sessionClosed" | "sessionArchived" | "sessionEnded" => "historyNotRestored",
                old => old,
            };
            assert_eq!(projected["ending"]["reason"], expected);
            assert_eq!(projected["ending"]["next"], original["next"]);
        }
        let status = RequestStatusResponse::Answered {
            address: address(),
            outcome: RequestStatusOutcome::OnRecord {
                waiting_reason: Some(switchboard_session_payloads::WaitingReason::Stopped),
                event_number: 1,
                standing: RequestStanding::Refused,
                refusal: Some(code),
            },
        };
        assert_eq!(status_reply(Version::V2, status.clone()), status);
        let bytes = serde_json::to_vec(&status_reply(Version::V1, status)).expect("status");
        let status: Value = serde_json::from_slice(&bytes).expect("JSON");
        assert_eq!(status["outcome"]["kind"], "onRecord");
        assert!(status["outcome"].get("waitingReason").is_none());
        assert_eq!(
            status["outcome"].get("refusal").and_then(Value::as_str),
            REASONS.contains(&reason).then_some(reason)
        );
        if !REASONS.contains(&reason) {
            assert!(status["outcome"].get("refusal").is_none());
        }
    }
}

#[test]
fn every_ending_is_readable_or_refused_at_the_outer_boundary() {
    let turn = || ID.parse().expect("turn");
    let item = || ID.parse().expect("item");
    let request = || ID.parse().expect("request");
    let known = [
        End::Received { event_number: 1 },
        End::Queued {
            event_number: 1,
            order: std::num::NonZeroU32::MIN,
            version: std::num::NonZeroU32::MIN,
        },
        End::Started {
            event_number: 1,
            turn_id: turn(),
            item_id: item(),
        },
        End::Steered {
            event_number: 1,
            turn_id: turn(),
            item_id: item(),
        },
        End::MayHaveHappened { event_number: 1 },
        End::StopRequested {
            event_number: 1,
            turn_id: turn(),
        },
        End::StopRequestedRecordingUnavailable { turn_id: turn() },
        End::QueueChanged {
            event_number: 1,
            change: QueueChange::Resumed,
        },
        End::BeingDelivered {
            target_request_id: request(),
        },
        End::AlreadyPlaced {
            target_request_id: request(),
        },
        End::Renamed {
            event_number: 1,
            title: "kept".into(),
        },
        End::Forked {
            event_number: 1,
            child: ForkedSession {
                session_id: "child".parse().expect("child"),
                central_session_id: ID.parse().expect("central"),
                history_id: ID.parse().expect("history"),
            },
        },
        unrecorded(Code::UnknownEntry),
    ];
    assert_eq!(known.len(), ENDINGS.len());
    for (ending, name) in known.into_iter().zip(ENDINGS) {
        assert_eq!(round_trip(ending)["ending"]["kind"], *name);
    }
    for ending in [
        End::CompactionStarted {
            event_number: 1,
            turn_id: turn(),
        },
        End::Closed { event_number: 1 },
        End::Reopened { event_number: 1 },
        End::Archived { event_number: 1 },
    ] {
        assert_eq!(round_trip(ending)["kind"], "refused");
    }
}

#[test]
fn v1_take_back_keeps_text_and_references_in_direct_and_staged_answers() {
    use switchboard_session_calls::PulledBackPart as Part;
    let image = Part::Attachment {
        attachment_id: ID.parse().expect("attachment"),
        name: "photo.png".into(),
        media_type: "image/png".into(),
        bytes: 12,
    };
    let text = Part::Text {
        text: "keep me".into(),
    };
    let reference = Part::ByReference {
        preview: "more".into(),
        body_ref: switchboard_session_payloads::LargeBodyRef {
            blob_id: ID.parse().expect("blob"),
            media_type: "text/plain".into(),
            name: "paste.txt".into(),
            full_bytes: 40_u64.into(),
            sha256_hex: "a".repeat(64).parse().expect("digest"),
            part_order: 1,
        },
    };
    for (parts, expected) in [
        (vec![image.clone()], vec![]),
        (
            vec![image.clone(), text.clone(), image, reference.clone()],
            vec![text, reference],
        ),
    ] {
        let end = End::QueueChanged {
            event_number: 9,
            change: QueueChange::PulledBack { parts },
        };
        let decoded = round_trip(end.clone());
        assert_eq!(
            decoded["ending"]["change"]["parts"],
            serde_json::to_value(expected).expect("parts")
        );
        let full = StageResponse::Command {
            response: CommandResponse::Answered {
                address: address(),
                request_id: ID.parse().expect("id"),
                ending: end,
            },
        };
        assert_eq!(stage_reply(Version::V2, full.clone()), full);
    }
}
