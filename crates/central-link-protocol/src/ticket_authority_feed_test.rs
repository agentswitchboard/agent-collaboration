use super::{
    AuthorityDelta, AuthorityFloor, PublishedKeyState, PublishedTicketKey, RevocationPush,
    RevocationSyncChunk, RevocationSyncReady,
};
use crate::{DataFrame, FrameDirection, LinkFrame, ProtocolError, decode_text, encode_text};
use serde_json::json;

const SYNC: &str = "019f0000-0000-7000-8000-00000000e001";
const MACHINE: &str = "019f0000-0000-7000-8000-00000000e002";
const PERSON: &str = "019f0000-0000-7000-8000-00000000e003";
const WORKSPACE: &str = "019f0000-0000-7000-8000-00000000e004";
const KID: &str = "019f0000-0000-7000-8000-00000000e005";

fn frame(value: serde_json::Value) -> String {
    value.to_string()
}

#[test]
fn a_subscription_travels_only_toward_central() {
    let text = frame(json!({
        "kind": "subscribeTicketAuthority",
        "syncId": SYNC,
        "targetMachineId": MACHINE,
    }));
    let LinkFrame::Data(DataFrame::SubscribeTicketAuthority(subscribe)) =
        decode_text(&text, FrameDirection::ToCentral).unwrap()
    else {
        panic!("not a subscription");
    };
    assert_eq!(subscribe.target_machine_id.as_str(), MACHINE);
    assert!(matches!(
        decode_text(&text, FrameDirection::ToRouter),
        Err(ProtocolError::WrongDirection)
    ));
}

#[test]
fn sync_frames_round_trip_toward_the_subscriber_and_never_toward_central() {
    let chunk = LinkFrame::Data(DataFrame::RevocationSyncChunk(RevocationSyncChunk {
        sync_id: SYNC.parse().unwrap(),
        snapshot_seq: 9,
        chunk_index: 0,
        is_last_chunk: true,
        ticket_keys: vec![PublishedTicketKey {
            kid: KID.parse().unwrap(),
            lifecycle: PublishedKeyState::Active,
            public_key: "AAAA".to_owned(),
        }],
        floors: vec![
            AuthorityFloor::Organization {
                revision: 3,
                admits: true,
            },
            AuthorityFloor::Membership {
                person_id: PERSON.parse().unwrap(),
                workspace_id: WORKSPACE.parse().unwrap(),
                workspace_auth_epoch: 2,
                reads_sessions: true,
            },
        ],
    }));
    let push = LinkFrame::Data(DataFrame::RevocationPush(RevocationPush {
        sync_id: SYNC.parse().unwrap(),
        stream_seq: 1,
        delta: AuthorityDelta::Floor {
            floor: AuthorityFloor::Allowance {
                workspace_id: WORKSPACE.parse().unwrap(),
                allowance_generation: 4,
                active: false,
            },
        },
    }));
    let ready = LinkFrame::Data(DataFrame::RevocationSyncReady(RevocationSyncReady {
        sync_id: SYNC.parse().unwrap(),
        last_stream_seq: 1,
        ready_durable_seq: 12,
    }));
    for frame in [chunk, push, ready] {
        let text = encode_text(&frame, FrameDirection::ToRouter).unwrap();
        assert_eq!(decode_text(&text, FrameDirection::ToRouter).unwrap(), frame);
        assert!(matches!(
            decode_text(&text, FrameDirection::ToCentral),
            Err(ProtocolError::WrongDirection)
        ));
    }
}

/// Every nested record decodes only from its named form; an array or an extra field is refused.
#[test]
fn nested_records_refuse_arrays_unknown_fields_and_non_v7_ids() {
    for text in [
        frame(json!({
            "kind": "revocationPush",
            "syncId": SYNC,
            "streamSeq": 1,
            "delta": {"kind": "ticketKeyRevoked", "kid": KID, "extra": 1},
        })),
        frame(json!({
            "kind": "revocationPush",
            "syncId": SYNC,
            "streamSeq": 1,
            "delta": ["ticketKeyRevoked", KID],
        })),
        frame(json!({
            "kind": "revocationPush",
            "syncId": "019f0000-0000-4000-8000-00000000e001",
            "streamSeq": 1,
            "delta": {"kind": "ticketKeyRevoked", "kid": KID},
        })),
        frame(json!({
            "kind": "subscribeTicketAuthority",
            "syncId": SYNC,
        })),
    ] {
        assert!(
            decode_text(&text, FrameDirection::ToRouter).is_err()
                && decode_text(&text, FrameDirection::ToCentral).is_err(),
            "{text}"
        );
    }
}
