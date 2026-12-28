use super::*;
use serde_json::json;

#[test]
fn direct_offer_preserves_the_resolved_sender_and_delivery_fields() {
    let id = "019f0000-0000-7000-8000-000000000001";
    let mut wire = json!({
        "kind":"deliver",
        "timeLeft": 1500,
        "message":{
            "messageId":id,"sender":{"kind":"actor","value":id},
            "target":{"machineId":id,"sessionId":"recipient"},
            "body":{"kind":"direct","body":"hello","delivery":"auto","replyTo":null},
            "state":{"kind":"queued"},"source":null
        },
        "sender":{
            "kind":"session","session":{"machineId":id,"sessionId":"sender"},
            "displayName":"Session display","machineLabel":"Machine label"
        }
    });
    for sender in [
        wire["sender"].clone(),
        json!({"kind":"person","personId":id,"displayName":"Person display"}),
        json!({"kind":"central"}),
    ] {
        wire["sender"] = sender;
        let frame = decode_text(&wire.to_string(), FrameDirection::ToRouter).unwrap();
        let encoded = encode_text(&frame, FrameDirection::ToRouter).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
            wire
        );
        assert!(decode_text(&wire.to_string(), FrameDirection::ToCentral).is_err());
    }
    for sender in [
        json!({"kind":"central","displayName":"extra"}),
        json!({"kind":"person","personId":id,"displayName":"   "}),
        json!({"kind":"session","session":{"machineId":id,"sessionId":"sender","endpoint":"codex-local"}}),
    ] {
        wire["sender"] = sender;
        assert!(decode_text(&wire.to_string(), FrameDirection::ToRouter).is_err());
    }
    wire.as_object_mut().unwrap().remove("sender");
    assert!(decode_text(&wire.to_string(), FrameDirection::ToRouter).is_err());
}

#[test]
fn scoped_status_reads_round_trip_in_their_wire_directions() {
    let id = "019f0000-0000-7000-8000-000000000001";
    let frames = [
        (
            FrameDirection::ToCentral,
            json!({
                "kind":"requestStatus", "correlationId":id,
                "caller":{"kind":"session","value":{"machineId":id,"sessionId":"provider/opaque"}},
                "query":{"requestId":id,"scope":{"kind":"workspace","workspaceId":id}}
            }),
        ),
        (
            FrameDirection::ToRouter,
            json!({
                "kind":"requestStatusReply", "correlationId":id,
                "result":{"kind":"refused","value":{"kind":"mail","reason":{"kind":"notSession"}}}
            }),
        ),
        (
            FrameDirection::ToRouter,
            json!({
                "kind":"reply", "correlationId":id,
                "result":{"kind":"workspace","reply":{"actors":[],"result":{
                    "kind":"done","answer":{"kind":"messageStatus","status":{"kind":"delivered","arrivedAt":"2030-03-17T17:46:40Z","deadlinePassed":false}}
                }}}
            }),
        ),
    ];
    for (direction, mut wire) in frames {
        let frame = decode_text(&wire.to_string(), direction).unwrap();
        let encoded = encode_text(&frame, direction).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
            wire
        );
        let reverse = match direction {
            FrameDirection::ToCentral => FrameDirection::ToRouter,
            FrameDirection::ToRouter => FrameDirection::ToCentral,
        };
        assert!(decode_text(&encoded, reverse).is_err());

        wire["extra"] = json!(true);
        assert!(decode_text(&wire.to_string(), direction).is_err());
    }
}

#[test]
fn status_frame_schema_closes_the_request_and_answer_envelopes() {
    let schema = serde_json::to_value(schemars::schema_for!(DataFrame)).unwrap();
    let variants = schema["oneOf"].as_array().unwrap();
    for (kind, required) in [
        (
            "requestStatus",
            ["caller", "correlationId", "kind", "query"].as_slice(),
        ),
        (
            "requestStatusReply",
            ["correlationId", "kind", "result"].as_slice(),
        ),
    ] {
        let variant = variants
            .iter()
            .find(|variant| variant["properties"]["kind"]["const"] == kind)
            .unwrap();
        assert_eq!(variant["additionalProperties"], false);
        let mut actual: Vec<_> = variant["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field.as_str().unwrap())
            .collect();
        actual.sort_unstable();
        assert_eq!(actual, required);
    }
}

#[test]
fn heartbeat_is_exact_unquoted_text_and_old_nonce_json_is_rejected() {
    assert_eq!(
        encode_text(&LinkFrame::Ping, FrameDirection::ToCentral).unwrap(),
        "ping"
    );
    assert_eq!(
        encode_text(&LinkFrame::Pong, FrameDirection::ToRouter).unwrap(),
        "pong"
    );
    assert_eq!(
        decode_text("ping", FrameDirection::ToCentral).unwrap(),
        LinkFrame::Ping
    );
    assert_eq!(
        decode_text("pong", FrameDirection::ToRouter).unwrap(),
        LinkFrame::Pong
    );
    for wire in [
        "\"ping\"",
        " ping",
        "ping\n",
        "PING",
        r#"{"kind":"ping","nonce":1}"#,
        r#"{"kind":"pong"}"#,
    ] {
        assert!(
            decode_text(wire, FrameDirection::ToCentral).is_err(),
            "{wire}"
        );
    }
    assert!(decode_text("pong", FrameDirection::ToCentral).is_err());
    assert!(encode_text(&LinkFrame::Ping, FrameDirection::ToRouter).is_err());
}

#[test]
fn welcome_reply_deliver_and_receipts_are_closed_and_directional() {
    let id = "01890f2e-7b4c-7cc0-98c4-000000000001";
    let fixtures = [
        (
            FrameDirection::ToRouter,
            json!({"kind":"welcome","machineId":id,"centralTime":"2030-01-01T00:00:00Z","effectiveExpiresAt":"2030-01-01T00:10:00Z"}),
        ),
        (
            FrameDirection::ToRouter,
            json!({"kind":"reply","correlationId":id,"result":{"kind":"workspace","reply":{"result":{"kind":"centralUnavailable"},"actors":[]}}}),
        ),
        (
            FrameDirection::ToRouter,
            json!({"kind":"deliver","timeLeft":1500,"sender":{"kind":"central"},"message":{"messageId":id,"sender":{"kind":"central"},"target":{"machineId":id,"sessionId":"s"},"body":{"kind":"direct","body":"hello","delivery":"auto","replyTo":null},"state":{"kind":"queued"},"source":null}}),
        ),
        (
            FrameDirection::ToCentral,
            json!({"kind":"receipts","correlationId":id,"receipts":[{"messageId":id,"kind":{"kind":"delivered","arrivedAt":"2030-01-01T00:00:00Z"}}]}),
        ),
        (
            FrameDirection::ToCentral,
            json!({"kind":"receipts","correlationId":id,"receipts":[{"messageId":id,"kind":{"kind":"refused","reason":"unknownSession"}}]}),
        ),
        (
            FrameDirection::ToCentral,
            json!({"kind":"receipts","correlationId":id,"receipts":[{"messageId":id,"kind":{"kind":"seen","completedAt":"2030-01-01T00:00:31Z"}}]}),
        ),
    ];
    for (direction, fixture) in fixtures {
        let encoded = fixture.to_string();
        let frame = decode_text(&encoded, direction).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encode_text(&frame, direction).unwrap())
                .unwrap(),
            fixture
        );
        let other = match direction {
            FrameDirection::ToCentral => FrameDirection::ToRouter,
            FrameDirection::ToRouter => FrameDirection::ToCentral,
        };
        assert!(decode_text(&encoded, other).is_err());
        let mut bad = fixture;
        bad["extra"] = json!(true);
        assert!(decode_text(&bad.to_string(), direction).is_err());
    }
    let welcome_without_deadline =
        json!({"kind":"welcome","machineId":id,"centralTime":"2030-01-01T00:00:00Z"});
    assert!(
        decode_text(
            &welcome_without_deadline.to_string(),
            FrameDirection::ToRouter
        )
        .is_err()
    );
    for fixture in [
        json!({"kind":"unknown"}),
        json!({"kind":"ack"}),
        json!({"kind":"ack","messageId":"bad"}),
        // An Ack must say how it answers; there is no per-send id, no
        // "refused for good" without a reason, and no outcome frame.
        json!({"kind":"ack","messageId":"01890f2e-7b4c-7cc0-98c4-000000000001"}),
        json!({"kind":"ack","messageId":"01890f2e-7b4c-7cc0-98c4-000000000001","sendId":"01890f2e-7b4c-7cc0-98c4-000000000001","answer":{"kind":"accepted"}}),
        json!({"kind":"ack","messageId":"01890f2e-7b4c-7cc0-98c4-000000000001","answer":"refusedForGood"}),
        json!({"kind":"messageOutcome","requestId":"01890f2e-7b4c-7cc0-98c4-000000000001","messageId":"01890f2e-7b4c-7cc0-98c4-000000000001","outcome":{"kind":"deliveredAfterAll"}}),
    ] {
        assert!(decode_text(&fixture.to_string(), FrameDirection::ToCentral).is_err());
    }
}

#[test]
fn mail_request_and_reply_reuse_the_existing_contract_without_wire_coercion() {
    let id = "01890f2e-7b4c-7cc0-98c4-000000000001";
    let fixtures = [
        (
            FrameDirection::ToCentral,
            json!({"kind":"request","request":{"correlationId":id,"caller":{"kind":"session","value":{"machineId":id,"sessionId":"s"}},"payload":{"kind":"mail","request":{"requestId":"01890f2e-7b4c-7cc0-98c4-000000000002","operation":{"kind":"setNoticeCadence","cadence":"m25"}}}}}),
        ),
        (
            FrameDirection::ToRouter,
            json!({"kind":"reply","correlationId":id,"result":{"kind":"mail","reply":{"kind":"centralUnavailable"}}}),
        ),
    ];
    for (direction, fixture) in fixtures {
        let parsed = decode_text(&fixture.to_string(), direction).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&encode_text(&parsed, direction).unwrap())
                .unwrap(),
            fixture
        );
    }
}

#[test]
fn batch_of_writes_round_trips_raw_json() {
    let fixture = json!({"kind":"batch","requests":[{"correlationId":"01890f2e-7b4c-7cc0-98c4-000000000001","caller":{"kind":"session","value":{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000002","sessionId":"s"}},"payload":{"kind":"workspace","request":{"workspaceId":"01890f2e-7b4c-7cc0-98c4-000000000003","requestId":"01890f2e-7b4c-7cc0-98c4-000000000004","operation":{"kind":"createArea","name":"Work","description":"Where the work happens"}}}}]});
    let frame = decode_text(&fixture.to_string(), FrameDirection::ToCentral).unwrap();
    let encoded = encode_text(&frame, FrameDirection::ToCentral).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&encoded).unwrap(),
        fixture
    );
}

fn batch_member(number: usize) -> serde_json::Value {
    json!({"correlationId":format!("01890f2e-7b4c-7cc0-98c4-{number:012x}"),"caller":{"kind":"session","value":{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000002","sessionId":"s"}},"payload":{"kind":"workspace","request":{"workspaceId":"01890f2e-7b4c-7cc0-98c4-000000000003","requestId":"01890f2e-7b4c-7cc0-98c4-000000000004","operation":{"kind":"createArea","name":"Work","description":"Where the work happens"}}}})
}

#[test]
fn batch_enforces_bound_and_unique_correlations_for_wire_and_constructor() {
    let members: Vec<_> = (0..64).map(batch_member).collect();
    let wire = json!({"kind":"batch", "requests":members});
    let frame = decode_text(&wire.to_string(), FrameDirection::ToCentral).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            &encode_text(&frame, FrameDirection::ToCentral).unwrap()
        )
        .unwrap(),
        wire
    );
    let LinkFrame::Data(DataFrame::Batch { requests }) = frame else {
        panic!("expected batch")
    };
    assert_eq!(requests.requests().len(), 64);
    let mut too_many = requests.into_requests();
    too_many.push(too_many[0].clone());
    assert!(crate::LinkRequestBatch::new(too_many).is_err());
    for requests in [
        vec![],
        (0..65).map(batch_member).collect(),
        vec![batch_member(1), batch_member(1)],
    ] {
        assert!(
            decode_text(
                &json!({"kind":"batch", "requests":requests}).to_string(),
                FrameDirection::ToCentral
            )
            .is_err()
        );
    }
}

#[test]
fn batch_rejects_reads_wrong_direction_unknown_fields_and_malformed_members() {
    let mut read = batch_member(1);
    read["payload"]["request"]["requestId"] = serde_json::Value::Null;
    read["payload"]["request"]["operation"] =
        serde_json::to_value(workspace_model::WorkspaceOperation::List {
            query: workspace_model::ListQuery::Areas {
                include_archived: false,
            },
            cursor: workspace_model::ListCursor::start(workspace_model::ListOrder::OldestFirst),
            limit: workspace_model::PageLimit::try_from(10).unwrap(),
        })
        .unwrap();
    let read_wire = json!({"kind":"batch","requests":[read]});
    assert!(decode_text(&read_wire.to_string(), FrameDirection::ToCentral).is_err());
    let valid = json!({"kind":"batch","requests":[batch_member(1)]});
    assert!(matches!(
        decode_text(&valid.to_string(), FrameDirection::ToRouter),
        Err(ProtocolError::WrongDirection)
    ));
    let frame = decode_text(&valid.to_string(), FrameDirection::ToCentral).unwrap();
    assert!(matches!(
        encode_text(&frame, FrameDirection::ToRouter),
        Err(ProtocolError::WrongDirection)
    ));
    let mut extra = valid.clone();
    extra["extra"] = json!(true);
    let mut member_extra = valid.clone();
    member_extra["requests"][0]["extra"] = json!(true);
    let mut invalid = valid;
    invalid["requests"][0]["payload"]["request"]["requestId"] = json!("bad");
    for wire in [
        extra,
        member_extra,
        invalid,
        json!({"kind":"batch", "requests":[null]}),
    ] {
        assert!(decode_text(&wire.to_string(), FrameDirection::ToCentral).is_err());
    }
}

#[test]
fn the_hard_cut_refuses_ack_and_checks_the_receipt_batch_before_dispatch() {
    use crate::{MAX_RECEIPTS, ReceiptResult};
    let id = "019f0000-0000-7000-8000-000000000003";
    let ack = serde_json::json!({"kind":"ack","messageId":id,"answer":{"kind":"accepted"}});
    assert!(decode_text(&ack.to_string(), FrameDirection::ToCentral).is_err());
    let receipt = serde_json::json!({
        "messageId":id,"kind":{"kind":"refused","reason":"ambiguousSession"}
    });
    for count in [0, 1, MAX_RECEIPTS, MAX_RECEIPTS + 1] {
        let frame = serde_json::json!({
            "kind":"receipts","correlationId":id,"receipts":vec![receipt.clone(); count]
        })
        .to_string();
        assert_eq!(
            decode_text(&frame, FrameDirection::ToCentral).is_ok(),
            (1..=64).contains(&count)
        );
        assert!(decode_text(&frame, FrameDirection::ToRouter).is_err());
    }
    let results = LinkFrame::Data(DataFrame::ReceiptResults {
        correlation_id: id.parse().unwrap(),
        results: vec![
            ReceiptResult::Recorded,
            ReceiptResult::AlreadySettled,
            ReceiptResult::NotApplicable,
            ReceiptResult::NoSuchMessage,
        ],
    });
    let wire = encode_text(&results, FrameDirection::ToRouter).unwrap();
    assert_eq!(
        decode_text(&wire, FrameDirection::ToRouter).unwrap(),
        results
    );
    assert!(decode_text(&wire, FrameDirection::ToCentral).is_err());
}

#[test]
fn offer_time_is_positive_whole_milliseconds_and_cannot_revive_an_initial_zero() {
    use crate::TimeLeft;
    let accepted = "2030-01-01T00:00:00Z"
        .parse::<workspace_model::Timestamp>()
        .unwrap();
    let cutoff = "2030-01-01T00:15:00Z"
        .parse::<workspace_model::Timestamp>()
        .unwrap();
    for (now, expected) in [
        ("2029-12-24T00:00:00Z", Some(604_800_000)),
        ("2029-12-31T23:50:00Z", Some(1_500_000)),
        ("2030-01-01T00:14:59.998900Z", Some(1)),
        ("2030-01-01T00:14:59.999900Z", None),
        ("2030-01-01T00:15:00Z", None),
    ] {
        let now = now.parse().unwrap();
        assert_eq!(
            TimeLeft::at_handoff(accepted, cutoff, now).map(u32::from),
            expected
        );
        assert_eq!(TimeLeft::at_handoff(accepted, accepted, now), None);
    }
    for bad in ["0", "-1", "604800001", "1.5"] {
        assert!(serde_json::from_str::<TimeLeft>(bad).is_err());
    }
}

#[test]
fn direct_delivery_rejects_storage_times_and_system_delivery_keeps_them() {
    let mut offer = serde_json::json!({
        "kind":"deliver",
        "sender":{"kind":"central"},
        "timeLeft":838000,
        "message":{
            "messageId":"01890f2e-7b4c-7cc0-98c4-000000000009",
            "sender":{"kind":"central"},
            "target":{"machineId":"01890f2e-7b4c-7cc0-98c4-000000000002","sessionId":"s"},
            "body":{"kind":"direct","body":"hello","delivery":"auto","replyTo":null},
            "state":{"kind":"queued"},
            "source":null
        }
    });
    let check =
        |offer: &serde_json::Value| decode_text(&offer.to_string(), FrameDirection::ToRouter);
    assert!(check(&offer).is_ok());
    offer["message"]["createdAt"] = serde_json::json!("2030-01-01T00:00:00Z");
    offer["message"]["updatedAt"] = serde_json::json!("2030-01-01T00:00:00Z");
    assert!(check(&offer).is_err());
    offer["message"]["body"] = serde_json::json!({"kind":"notice","items":[]});
    assert!(check(&offer).is_err());
    offer.as_object_mut().unwrap().remove("timeLeft");
    let system = check(&offer).unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            &encode_text(&system, FrameDirection::ToRouter).unwrap()
        )
        .unwrap(),
        offer
    );
}

#[test]
fn removed_direct_message_receipt_kinds_and_fields_fail_the_frame_decoder() {
    let message_id = "019f0000-0000-7000-8000-000000000003";
    let correlation_id = "019f0000-0000-7000-8000-000000000004";
    let arrived_at = "2030-01-01T00:00:00Z";
    let closed = json!({
        "kind":"receipts",
        "correlationId":correlation_id,
        "receipts":[{"messageId":message_id,"kind":{"kind":"refused","reason":"sessionClosed"}}],
    });
    assert!(decode_text(&closed.to_string(), FrameDirection::ToCentral).is_ok());
    for receipt_kind in [
        json!({"kind":"notSeen","waiting":"busy"}),
        json!({"kind":"delivered","arrivedAt":arrived_at,"waiting":"busy"}),
        json!({"kind":"delivered","arrivedAt":arrived_at,"waiting":null}),
        json!({"kind":"refused","reason":"unknownRefusal"}),
    ] {
        let wire = json!({
            "kind":"receipts",
            "correlationId":correlation_id,
            "receipts":[{"messageId":message_id,"kind":receipt_kind}],
        });
        assert!(
            decode_text(&wire.to_string(), FrameDirection::ToCentral).is_err(),
            "removed receipt vocabulary decoded: {wire}"
        );
    }
}
